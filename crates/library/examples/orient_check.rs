//! cargo run -p storylight-library --example orient_check -- <file.CR3>
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let p = std::path::Path::new(&path);
    // 1) RawImage.orientation (rawler's own reading; the pipeline reads the EXIF tag, see 2)
    match rawler::decode_file(p) {
        Ok(raw) => println!("raw.orientation = {:?}", raw.orientation),
        Err(e) => println!("decode_file err: {e:?}"),
    }
    // 2) EXIF orientation via raw_metadata (what slcli/import uses)
    let rf = rawler::rawsource::RawSource::new(p).unwrap();
    match rawler::get_decoder(&rf) {
        Ok(dec) => match dec.raw_metadata(&rf, &Default::default()) {
            Ok(md) => println!("exif.orientation = {:?}", md.exif.orientation),
            Err(e) => println!("raw_metadata err: {e:?}"),
        },
        Err(e) => println!("get_decoder err: {e:?}"),
    }
}
