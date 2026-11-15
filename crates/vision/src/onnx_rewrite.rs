//! The LaMa graph, made runnable on DirectML (#913, from the research in #910).
//!
//! Carve's `lama_fp32.onnx` writes each FFT as matrix multiplies. DirectML refuses 144 of them (a 2-D matrix against a
//! rank-5 tensor, error 80070057), and the rank-4 by 2-D ones and the `Einsum "ij,jk->ik"` nodes are plain matrix
//! multiplies it handles better as such. The rewrite is the same arithmetic in different node shapes:
//!
//! - `m5`: `MatMul(A[I,K], X[..,K,1])` becomes `Reshape X to [N,K]`, `Transpose A`, a 2-D `MatMul`, `Reshape` back.
//! - `m4`: `MatMul(X[..,K], B[K,J])` becomes `Reshape X to [N,K]`, a 2-D `MatMul`, `Reshape` back.
//! - `es`: `Einsum "ij,jk->ik"` becomes `MatMul`.
//!
//! The model file is edited as protobuf bytes, with no ONNX library: every node but the 432 named in
//! `lama_rewrite_table.txt` is copied through untouched. The table (node name, kind, K, output shape) was read off
//! the shape-inferred graph of the pinned file (`E:\research\909-dml\table_fix.py` makes it), and the file is the same on
//! every machine, so the output is byte for byte the same everywhere: [`crate::models`] pins its sha256.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};

const TABLE: &str = include_str!("lama_rewrite_table.txt");

/// How many nodes of each kind were rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub matmul_5d: usize,
    pub matmul_4d: usize,
    pub einsum: usize,
}

struct Entry {
    kind: &'static str,
    k: i64,
    out: Vec<i64>,
}

fn table() -> HashMap<&'static str, Entry> {
    TABLE
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let mut p = l.split('\t');
            let name = p.next().expect("name");
            let kind = p.next().expect("kind");
            let k = p.next().expect("k").parse().expect("k number");
            let out = p.next().unwrap_or("").split(',').filter(|s| !s.is_empty()).map(|s| s.parse().expect("dim")).collect();
            (name, Entry { kind, k, out })
        })
        .collect()
}

// ---- the protobuf wire format, as much of it as ONNX needs ----

struct Field {
    /// Where the field starts (its tag), where its payload starts, where it ends.
    start: usize,
    payload: usize,
    end: usize,
    num: u32,
}

fn varint(buf: &[u8], at: &mut usize) -> Result<u64> {
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let b = *buf.get(*at).ok_or_else(|| anyhow!("protobuf ends inside a number"))?;
        *at += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
        if shift > 63 {
            bail!("protobuf number too long");
        }
    }
}

fn fields(buf: &[u8]) -> Result<Vec<Field>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < buf.len() {
        let start = at;
        let tag = varint(buf, &mut at)?;
        let (num, wire) = ((tag >> 3) as u32, tag & 7);
        let payload;
        match wire {
            0 => {
                payload = at;
                varint(buf, &mut at)?;
            }
            1 => {
                payload = at;
                at += 8;
            }
            2 => {
                let len = varint(buf, &mut at)? as usize;
                payload = at;
                at += len;
            }
            5 => {
                payload = at;
                at += 4;
            }
            w => bail!("protobuf wire type {w} is not one ONNX uses"),
        }
        if at > buf.len() {
            bail!("protobuf field runs past its end");
        }
        out.push(Field { start, payload, end: at, num });
    }
    Ok(out)
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn put_bytes(out: &mut Vec<u8>, num: u32, data: &[u8]) {
    put_varint(out, u64::from(num) << 3 | 2);
    put_varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

fn put_num(out: &mut Vec<u8>, num: u32, v: u64) {
    put_varint(out, u64::from(num) << 3);
    put_varint(out, v);
}

/// A NodeProto: inputs (1), outputs (2), name (3), op_type (4), attributes (5).
fn node(op: &str, inputs: &[impl AsRef<str>], outputs: &[impl AsRef<str>], name: &str, perm: Option<&[i64]>) -> Vec<u8> {
    let mut n = Vec::new();
    for i in inputs {
        put_bytes(&mut n, 1, i.as_ref().as_bytes());
    }
    for o in outputs {
        put_bytes(&mut n, 2, o.as_ref().as_bytes());
    }
    put_bytes(&mut n, 3, name.as_bytes());
    put_bytes(&mut n, 4, op.as_bytes());
    if let Some(p) = perm {
        // AttributeProto: name (1), type (20) = INTS (7), ints (8).
        let mut a = Vec::new();
        put_bytes(&mut a, 1, b"perm");
        for v in p {
            put_num(&mut a, 8, *v as u64);
        }
        put_num(&mut a, 20, 7);
        put_bytes(&mut n, 5, &a);
    }
    n
}

/// An int64 TensorProto initializer (a shape): dims (1), data_type (2) = INT64 (7), name (8), raw_data (9).
fn shape_tensor(name: &str, values: &[i64]) -> Vec<u8> {
    let mut t = Vec::new();
    put_num(&mut t, 1, values.len() as u64);
    put_num(&mut t, 2, 7);
    put_bytes(&mut t, 8, name.as_bytes());
    let raw: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    put_bytes(&mut t, 9, &raw);
    t
}

enum Piece<'a> {
    Raw(&'a [u8]),
    Own(Vec<u8>),
}

impl Piece<'_> {
    fn bytes(&self) -> &[u8] {
        match self {
            Piece::Raw(b) => b,
            Piece::Own(v) => v,
        }
    }
}

fn s(buf: &[u8], f: &Field) -> Result<String> {
    Ok(std::str::from_utf8(&buf[f.payload..f.end]).context("a node string is not text")?.to_string())
}

/// Rewrite the LaMa file at `src` into `dst` (written whole; the caller renames it into place).
pub fn rewrite_lama_for_directml(src: &Path, dst: &Path) -> Result<Stats> {
    let data = std::fs::read(src).with_context(|| format!("reading {}", src.display()))?;
    rewrite_lama_bytes(&data, dst)
}

fn rewrite_lama_bytes(data: &[u8], dst: &Path) -> Result<Stats> {
    let table = table();
    let top = fields(data)?;
    let graph = top.iter().find(|f| f.num == 7).ok_or_else(|| anyhow!("no graph in the model file"))?;
    let gbuf = &data[graph.payload..graph.end];
    let mut stats = Stats { matmul_5d: 0, matmul_4d: 0, einsum: 0 };
    let mut pieces: Vec<Piece> = Vec::new();
    let mut extra: Vec<Vec<u8>> = Vec::new(); // new initializers
    let mut uid = 0usize;
    let mut shape = |extra: &mut Vec<Vec<u8>>, values: &[i64]| -> String {
        uid += 1;
        let name = format!("fixdml_{uid}");
        extra.push(shape_tensor(&name, values));
        name
    };
    for f in fields(gbuf)? {
        if f.num != 1 {
            pieces.push(Piece::Raw(&gbuf[f.start..f.end]));
            continue;
        }
        let nb = &gbuf[f.payload..f.end];
        let nf = fields(nb)?;
        let name = nf.iter().find(|x| x.num == 3).map(|x| s(nb, x)).transpose()?.unwrap_or_default();
        let op = nf.iter().find(|x| x.num == 4).map(|x| s(nb, x)).transpose()?.unwrap_or_default();
        let entry = table.get(name.as_str()).filter(|e| match e.kind {
            "m5" | "m4" => op == "MatMul",
            _ => op == "Einsum",
        });
        let Some(e) = entry else {
            pieces.push(Piece::Raw(&gbuf[f.start..f.end]));
            continue;
        };
        let ins: Vec<String> = nf.iter().filter(|x| x.num == 1).map(|x| s(nb, x)).collect::<Result<_>>()?;
        let outs: Vec<String> = nf.iter().filter(|x| x.num == 2).map(|x| s(nb, x)).collect::<Result<_>>()?;
        if ins.len() != 2 || outs.len() != 1 {
            bail!("node {name} has {} inputs and {} outputs", ins.len(), outs.len());
        }
        let mut new: Vec<Vec<u8>> = Vec::new();
        match e.kind {
            "m5" => {
                let n: i64 = e.out[..e.out.len() - 2].iter().product();
                let (r1, t, y) = (format!("{name}_fx_r1"), format!("{name}_fx_t"), format!("{name}_fx_y"));
                let (s1, s2) = (shape(&mut extra, &[n, e.k]), shape(&mut extra, &e.out));
                new.push(node("Reshape", &[&ins[1], &s1], &[&r1], &format!("{r1}n"), None));
                new.push(node("Transpose", &[&ins[0]], &[&t], &format!("{t}n"), Some(&[1, 0])));
                new.push(node("MatMul", &[&r1, &t], &[&y], &format!("{name}_fx_mm"), None));
                new.push(node("Reshape", &[&y, &s2], &[&outs[0]], &format!("{name}_fx_r2"), None));
                stats.matmul_5d += 1;
            }
            "m4" => {
                let n: i64 = e.out[..e.out.len() - 1].iter().product();
                let (r1, y) = (format!("{name}_fx_r1"), format!("{name}_fx_y"));
                let (s1, s2) = (shape(&mut extra, &[n, e.k]), shape(&mut extra, &e.out));
                new.push(node("Reshape", &[&ins[0], &s1], &[&r1], &format!("{r1}n"), None));
                new.push(node("MatMul", &[&r1, &ins[1]], &[&y], &format!("{name}_fx_mm"), None));
                new.push(node("Reshape", &[&y, &s2], &[&outs[0]], &format!("{name}_fx_r2"), None));
                stats.matmul_4d += 1;
            }
            _ => {
                new.push(node("MatMul", &[&ins[0], &ins[1]], &[&outs[0]], &format!("{name}_fx_es"), None));
                stats.einsum += 1;
            }
        }
        for n in new {
            let mut p = Vec::with_capacity(n.len() + 6);
            put_bytes(&mut p, 1, &n);
            pieces.push(Piece::Own(p));
        }
    }
    if stats.matmul_5d + stats.matmul_4d + stats.einsum != table.len() {
        bail!("this is not the LaMa file the rewrite was made for: {} of {} nodes found", stats.matmul_5d + stats.matmul_4d + stats.einsum, table.len());
    }
    for t in &extra {
        let mut p = Vec::with_capacity(t.len() + 6);
        put_bytes(&mut p, 5, t);
        pieces.push(Piece::Own(p));
    }
    let glen: usize = pieces.iter().map(|p| p.bytes().len()).sum();
    let tmp = {
        let mut p = dst.as_os_str().to_owned();
        p.push(".part");
        std::path::PathBuf::from(p)
    };
    let written = (|| -> Result<()> {
        let mut out = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?);
        for f in &top {
            if f.num == 7 {
                let mut head = Vec::new();
                put_varint(&mut head, 7 << 3 | 2);
                put_varint(&mut head, glen as u64);
                out.write_all(&head)?;
                for p in &pieces {
                    out.write_all(p.bytes())?;
                }
            } else {
                out.write_all(&data[f.start..f.end])?;
            }
        }
        out.flush()?;
        Ok(())
    })();
    match written.and_then(|()| std::fs::rename(&tmp, dst).with_context(|| format!("putting {} in place", dst.display()))) {
        Ok(()) => Ok(stats),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_has_the_432_nodes_of_the_three_kinds() {
        let t = table();
        assert_eq!(t.len(), 432);
        assert_eq!(t.values().filter(|e| e.kind == "m5").count(), 144);
        assert_eq!(t.values().filter(|e| e.kind == "m4").count(), 72);
        assert_eq!(t.values().filter(|e| e.kind == "es").count(), 216);
    }

    #[test]
    fn the_wire_format_round_trips_a_node() {
        let n = node("Transpose", &["a"], &["b"], "t", Some(&[1, 0]));
        let f = fields(&n).unwrap();
        assert_eq!(f.iter().map(|x| x.num).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5]);
        assert_eq!(s(&n, &f[3]).unwrap(), "Transpose");
        let t = shape_tensor("c", &[7, 64]);
        let f = fields(&t).unwrap();
        assert_eq!(&t[f[3].payload..f[3].end], [7i64.to_le_bytes(), 64i64.to_le_bytes()].concat().as_slice());
    }

    #[test]
    fn a_file_that_is_not_lama_is_refused_and_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("sl-rewrite-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut graph = Vec::new();
        put_bytes(&mut graph, 1, &node("Relu", &["a"], &["b"], "r", None));
        let mut model = Vec::new();
        put_num(&mut model, 1, 8);
        put_bytes(&mut model, 7, &graph);
        let dst = dir.join("out.onnx");
        let e = rewrite_lama_bytes(&model, &dst).unwrap_err().to_string();
        assert!(e.contains("not the LaMa file"), "{e}");
        assert!(!dst.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real file: `STORYLIGHT_LAMA_ORIGINAL` names Carve's `lama_fp32.onnx` (208,044,816 bytes). The rewrite is made twice and both
    /// come out as the file `models.rs` pins, so it is reproducible and the pin is the rewrite's.
    #[test]
    #[ignore = "needs Carve's lama_fp32.onnx, named by STORYLIGHT_LAMA_ORIGINAL"]
    fn the_real_lama_file_is_rewritten_to_the_pinned_one() {
        use sha2::{Digest, Sha256};
        let src = std::env::var("STORYLIGHT_LAMA_ORIGINAL").expect("STORYLIGHT_LAMA_ORIGINAL");
        let d = crate::models::find("remove").expect("remove").derived[0];
        let dir = std::env::temp_dir().join(format!("sl-lama-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for run in 0..2 {
            let dst = dir.join(format!("out{run}.onnx"));
            let st = rewrite_lama_for_directml(Path::new(&src), &dst).unwrap();
            assert_eq!(st, Stats { matmul_5d: 144, matmul_4d: 72, einsum: 216 });
            let bytes = std::fs::read(&dst).unwrap();
            eprintln!("rewritten: {} bytes sha256 {}", bytes.len(), crate::models::hex(&Sha256::digest(&bytes)));
            assert_eq!(bytes.len() as u64, d.bytes);
            assert_eq!(crate::models::hex(&Sha256::digest(&bytes)), d.sha256);
            if let (0, Ok(keep)) = (run, std::env::var("STORYLIGHT_LAMA_KEEP")) {
                std::fs::copy(&dst, keep).unwrap();
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
