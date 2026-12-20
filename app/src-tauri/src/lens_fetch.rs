//! The lensfun database, fetched the first time a photo wants lens correction and no folder is set (#1109; JW's yes,
//! store 269). The files are those of one commit of the lensfun project, each with its size and sha256 pinned here: the
//! download the models use (`storylight_vision::models`) keeps a file only when both match. Nothing is shipped with the
//! app; the data is CC BY-SA 3.0 (NOTICE, THIRD-PARTY.md), and its licence text is fetched with it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use storylight_vision::models::{self, File, Model};

use crate::applog;
use crate::tasks;

/// Published when the database arrived or could not be fetched: the open photo asks again for its profile.
pub const CHANGED: &str = "lens.database.changed";

macro_rules! files {
    ($(($name:literal, $path:literal, $bytes:literal, $sha:literal)),+ $(,)?) => {
        &[$(File {
            name: $name,
            url: Some(concat!("https://raw.githubusercontent.com/lensfun/lensfun/4305b30012fc9fff7fe167dafd140116837be698/", $path)),
            bytes: $bytes,
            sha256: $sha,
        }),+]
    };
}

/// The database as a download. Not one of [`models::MODELS`]: it is not a model, and it is not offered as one.
pub static LENSFUN: Model = Model {
    id: "lensfun",
    what: "The lensfun lens database, for lens corrections.",
    files: files![
        ("6x6.xml", "data/db/6x6.xml", 29550, "ca13c2756b32d728675372695c072517a0e38af5eff2ecd3e17599dee7fc58b3"),
        ("actioncams.xml", "data/db/actioncams.xml", 17188, "79a5da0322574b95690464444c9d9ba1da0e1f827da44fd6bff120a0ec10e4b4"),
        ("compact-canon.xml", "data/db/compact-canon.xml", 247046, "bae47e4b3a0f8852641038ae2dcca5b28ed7965e65ca795fd676f9de857c4670"),
        ("compact-casio.xml", "data/db/compact-casio.xml", 6889, "ab35433879c4574ef8f97cd4e3d114d7ff8db4e7279da9d502fc9e911b51ee27"),
        ("compact-fujifilm.xml", "data/db/compact-fujifilm.xml", 67954, "58af9ebef2410c428ae2c5d01003d2247330d47d918823e63522b4d897a997d1"),
        ("compact-kodak.xml", "data/db/compact-kodak.xml", 2091, "377018ccd74f58e966b37a11e5a8689be4268153bebece9f1f2a0dbfa8234845"),
        ("compact-konica-minolta.xml", "data/db/compact-konica-minolta.xml", 13349, "832a7473951ab625e10c48af6cf60f89b57280016d45729e2584cf9e41ad3cc7"),
        ("compact-leica.xml", "data/db/compact-leica.xml", 9376, "32d9641c0694498bd1fc0ea08be6b7739d078fd14545573330c755cc459671a1"),
        ("compact-nikon.xml", "data/db/compact-nikon.xml", 40003, "5393bdb8223e13d21b85818e96571e97c035470b49b0452dfcedc2e1ff512d3b"),
        ("compact-olympus.xml", "data/db/compact-olympus.xml", 34454, "7637d469ad54a02ebce9492a9aa9424a2ff1ec07b0398158076f762fdc08389b"),
        ("compact-panasonic.xml", "data/db/compact-panasonic.xml", 70621, "f191fc2a5d49fb50c06f4c399ee8c1a83a05f93a0efaecd352ec5c1479b8e60b"),
        ("compact-pentax.xml", "data/db/compact-pentax.xml", 6689, "596fae3edaadcf2d90ae930fc1bec42597ca0b2bd11842e686e1b915f3736390"),
        ("compact-ricoh.xml", "data/db/compact-ricoh.xml", 18424, "46df96ebc367d5170cb6b7dfc3742093f0ad946264518fc5488573ba052f29d7"),
        ("compact-samsung.xml", "data/db/compact-samsung.xml", 13875, "36e3a778046d56385c387d48474cd32a89a5da94d99e640b5ce716ce747f898d"),
        ("compact-sigma.xml", "data/db/compact-sigma.xml", 2395, "0ddc265e3e580da05dcd4664d1b9c2464838d74dd02519c826520950c8f1759e"),
        ("compact-sony.xml", "data/db/compact-sony.xml", 126390, "6b1e5ec3710915f04eceffb87eafdfded4b56d5b4bc58d5086ae59f7d3c066f0"),
        ("contax.xml", "data/db/contax.xml", 1696, "5eba12e6fd4913470afb6fe25fee47a263084b6cec830297273909872f47669a"),
        ("generic.xml", "data/db/generic.xml", 5416, "cd572d4110981546b2c4cd296c2ff16755b30063fa136d8b06ad2ca13ab4c59f"),
        ("mil-canon.xml", "data/db/mil-canon.xml", 247994, "2de8e9467a6af6f83cc9da834d3d3b94d1aaf54519f60c68ac6bc02780a77516"),
        ("mil-fujifilm.xml", "data/db/mil-fujifilm.xml", 213487, "f34c9cffcd2e1b3065360d0c041e7c0b25dbf7331baaa80b95dc10e48a4d9253"),
        ("mil-hasselblad.xml", "data/db/mil-hasselblad.xml", 1048, "13e1fa55d36c2ed7d22964c21ce6c21d887bfe4506e840e425da1ce4157c3756"),
        ("mil-leica.xml", "data/db/mil-leica.xml", 11663, "c691037e2e0743388473c2a0545e340462c412b7e3b57e451f4f9c89dde2388a"),
        ("mil-nikon.xml", "data/db/mil-nikon.xml", 188166, "c8361885b002681e3cee4cf91d47938033f11f5a4d5ff0ef60d062a71cd1a03b"),
        ("mil-olympus.xml", "data/db/mil-olympus.xml", 147123, "989a3d88ef07a286efc2755df214792fdf71d60366932a1b369a77ad39cf2abb"),
        ("mil-panasonic.xml", "data/db/mil-panasonic.xml", 299264, "eb5f01f33e65721f3900786d5970c7e220dd042aaa56968be33c009a358ff3c5"),
        ("mil-pentax.xml", "data/db/mil-pentax.xml", 1385, "675a94f52794868ad9f1d79e17b7128783c34b3db23e9eac346c5963812a16e5"),
        ("mil-samsung.xml", "data/db/mil-samsung.xml", 13007, "10130e9e125e0882a16fd3033cfed0175e9c14cb7d35e630cdb94736f27e5dc3"),
        ("mil-samyang.xml", "data/db/mil-samyang.xml", 25990, "ae3bf262f12facdc6f81b837cf6d36fdde2a930d2bfb0918d5abaa47fcfea3ab"),
        ("mil-sigma.xml", "data/db/mil-sigma.xml", 128615, "c7feb734e6dbd00d198f12d750f8c480746b82016337c3bcbf4892c6bdbffcbb"),
        ("mil-sony.xml", "data/db/mil-sony.xml", 274541, "f9f7e5d7461ac58f76eb55dcc5b211f2e9a451402ddb4a9ecb12d1e4dc04f2b8"),
        ("mil-tamron.xml", "data/db/mil-tamron.xml", 108177, "64077167f06e25b1a9393eaefd8ceb9b288c7ad20b046c2d97c83fbca536b6b6"),
        ("mil-tokina.xml", "data/db/mil-tokina.xml", 1014, "addb27bd82b0d729644b9da1342f92401f63cc5945309ed17f38f4b7af1649e3"),
        ("mil-zeiss.xml", "data/db/mil-zeiss.xml", 19171, "ef8a238904fc9ea6fdb6171863dfd70cd94814af19ecd8c31ee000ca1864589d"),
        ("misc.xml", "data/db/misc.xml", 180258, "1d7e169a68544274ab47634c520f6f157a30f72c800989c0a0004e94467b2807"),
        ("om-system.xml", "data/db/om-system.xml", 45205, "ab7cfcfd4c4023f7d0affd87a971e93a391d4d11952b9bf0436aa7967e68880e"),
        ("rf-leica.xml", "data/db/rf-leica.xml", 6712, "f93636e1980ad308d1873cc3ac078cdc77c0d529d777cd45c5c8d0e4781981e3"),
        ("slr-canon.xml", "data/db/slr-canon.xml", 790897, "72d6f2733bc5eae96aae2f59cb46eee24f27a8c754232922dd8dff8191b8ee28"),
        ("slr-hasselblad.xml", "data/db/slr-hasselblad.xml", 642, "97602c467699904bf101179ea2fa24f05f3e1879250498a6ba306cd95a3b7a6b"),
        ("slr-konica-minolta.xml", "data/db/slr-konica-minolta.xml", 47170, "5639ca94f121f609247c2c120b65830b3ef7784db6ecfa7e8eb3d29ff5046c1b"),
        ("slr-leica.xml", "data/db/slr-leica.xml", 432, "c5e74cb511712e99ed60a066e85c842fea58f693c5039c3819485619f5293d0e"),
        ("slr-nikon.xml", "data/db/slr-nikon.xml", 551265, "aa770005b85567721038456183cfdbf6b6cea51b33a399b291f447287b9e91db"),
        ("slr-olympus.xml", "data/db/slr-olympus.xml", 116602, "f7693b6779edd8ed10d7dc23113669255bfa4987cea7db0e843f7f5f2bbbe615"),
        ("slr-panasonic.xml", "data/db/slr-panasonic.xml", 419, "cd79acb49d9ce5f2a4cecc572b3e117f03da380bed2dcbfd52327192d8ce2381"),
        ("slr-pentax.xml", "data/db/slr-pentax.xml", 210117, "93be1fe9263e06d7d69a8a6ae10cb52f23cad08ddc44f57f749e1ca288bc0c6e"),
        ("slr-ricoh.xml", "data/db/slr-ricoh.xml", 2869, "c835798136a53535fdf4f81312ac9aad0ea3de3ef732c183d8cc4d2f432011d9"),
        ("slr-samsung.xml", "data/db/slr-samsung.xml", 1110, "dc0a29e424ff96e4316ddeb76126fa6f6c73a8836905a3e1f56f0c493826148f"),
        ("slr-samyang.xml", "data/db/slr-samyang.xml", 16811, "fb1585bea91f5f59e1fae8811dd76c92252ee5d52e3647df2aff4695048443b5"),
        ("slr-schneider.xml", "data/db/slr-schneider.xml", 5890, "de607cfe4ba6e7debc61e282ce39b72825c07601572e14af2bc9108ba67faf81"),
        ("slr-sigma.xml", "data/db/slr-sigma.xml", 444640, "f55f41c144fbb72e3c51d2dfef40e918930d37db1b4150bd02bd746406c036d2"),
        ("slr-soligor.xml", "data/db/slr-soligor.xml", 573, "1aba0aab19bce87ea86175b6551cb5306a512eb54be1698b89991b86008f6a04"),
        ("slr-sony.xml", "data/db/slr-sony.xml", 88865, "e5ca7f532afe23ff380bf2f9e5458f687bed603355d73a254d85c4e692942fdc"),
        ("slr-tamron.xml", "data/db/slr-tamron.xml", 201992, "c62090789cebe6bbb663111c6e97beeb1111852bb735088e29cf8782df4bab45"),
        ("slr-tokina.xml", "data/db/slr-tokina.xml", 91977, "b1213eda81a613bc3976340398c6b8ce8b7dc29423476fc565d5f8e5cf612ecf"),
        ("slr-ussr.xml", "data/db/slr-ussr.xml", 19024, "1fd6acc8a8f40373379bea2899ffd96fc34b22d9b044d0474dabd4c89af44efb"),
        ("slr-vivitar.xml", "data/db/slr-vivitar.xml", 2157, "c5c67e3fe38e8fa19044acadc7730047690435f66aac563f55ffe04997a88111"),
        ("slr-zeiss.xml", "data/db/slr-zeiss.xml", 14957, "49aa211a41fd5fe391d26af5fa65bdf9428d60863ffff15d3916fa1c520dc101"),
        ("COPYING.CC_BY-SA_3.0", "data/COPYING.CC_BY-SA_3.0", 22240, "3f941b3b89cf7b8370ceb83cc76d2120d471b58735d8ca60238a751a48d7f72f"),
    ],
    derived: &[],
};

/// Where the fetched copy lives, beside the catalog.
pub fn dir() -> PathBuf {
    storylight_ingest::localdata::roaming_dir().join("Storylight").join("lensfun")
}

/// Where the fetch stands in this run of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetch {
    /// Not asked for.
    Idle,
    Fetching,
    /// It did not arrive: not tried again until the next start.
    Failed,
}

pub struct State(AtomicU8);

static STATE: State = State::new();

impl State {
    pub const fn new() -> State {
        State(AtomicU8::new(0))
    }

    pub fn now(&self) -> Fetch {
        match self.0.load(Ordering::Acquire) {
            1 => Fetch::Fetching,
            2 => Fetch::Failed,
            _ => Fetch::Idle,
        }
    }

    fn set(&self, to: Fetch) {
        self.0.store(to as u8, Ordering::Release);
    }

    /// Is this caller the one that starts the fetch? Never with a folder set or the database there.
    pub fn claim(&self, setting: &str, present: bool) -> bool {
        setting.trim().is_empty() && !present && self.0.compare_exchange(Fetch::Idle as u8, Fetch::Fetching as u8, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }
}

/// The folder to read the database from: the one set in Settings, else the fetched copy once it is whole, else none ("").
pub fn folder_in(setting: &str, fetched: &Path, db: &Model) -> String {
    let set = setting.trim();
    match set.is_empty() && db.present(fetched) {
        true => fetched.to_string_lossy().into_owned(),
        false => set.to_string(),
    }
}

/// Fetch `db` into `into`, keeping `state` true to the outcome.
pub fn run(db: &Model, into: &Path, state: &State, progress: &mut dyn FnMut(u64, u64) -> bool) -> anyhow::Result<()> {
    let got = models::download(db, into, progress);
    state.set(if got.is_ok() { Fetch::Idle } else { Fetch::Failed });
    got
}

/// The fetched copy was seen whole: it stays so, and the files are not looked at again (the render cache asks per picture).
static WHOLE: AtomicBool = AtomicBool::new(false);

fn whole() -> bool {
    if WHOLE.load(Ordering::Relaxed) {
        return true;
    }
    let there = LENSFUN.present(&dir());
    WHOLE.store(there, Ordering::Relaxed);
    there
}

/// [`folder_in`] for the app's own database and folder.
pub fn folder(setting: &str) -> String {
    let set = setting.trim();
    match set.is_empty() && whole() {
        true => dir().to_string_lossy().into_owned(),
        false => set.to_string(),
    }
}

pub fn now() -> Fetch {
    STATE.now()
}

/// A photo wants lens correction: start the fetch, as a task, if nothing is there to correct it with. Returns at once.
/// Without a running app (a test) nothing is ever fetched.
pub fn fetch_if_needed(setting: &str) {
    if tasks::app_handle().is_none() || !setting.trim().is_empty() || !STATE.claim(setting, whole()) {
        return;
    }
    let spec = tasks::Spec {
        kind: "lens-database",
        label: format!("Fetch the lens database ({:.0} MB)", LENSFUN.total_bytes() as f64 / 1e6),
        resource: tasks::Resource::Io,
        class: tasks::Class::Action,
        total: (LENSFUN.total_bytes() / 1024) as usize,
        writes_disk: false,
    };
    tasks::spawn_job_task(spec, move |task| {
        let cancel = storylight_pipeline::CancelFlag::default();
        tasks::register_cancel(task, cancel.clone());
        let got = run(&LENSFUN, &dir(), &STATE, &mut |done, _| {
            tasks::progress(task, (done / 1024) as usize);
            !cancel.is_set()
        });
        if let Err(e) = &got {
            applog::warn("lens", &format!("the lens database was not fetched; it is tried again at the next start: {e:#}"));
        }
        crate::bus_bridge::publish(CHANGED, serde_json::json!({}));
        match got {
            Ok(()) => Ok(dir().to_string_lossy().into_owned()),
            Err(e) if e.is::<models::Cancelled>() => Err(storylight_pipeline::Cancelled.into()),
            Err(e) => Err(e),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-lensfetch-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A one-file database served once from this machine, pinned to `pinned`'s sha256.
    fn served(body: &'static [u8], pinned: &[u8]) -> Model {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/a.xml", l.local_addr().unwrap().port());
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let _ = s.read(&mut [0u8; 2048]);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(body);
            }
        });
        let sha = storylight_vision::models::hex(&Sha256::digest(pinned));
        let file = File { name: "a.xml", url: Some(url.leak()), bytes: body.len() as u64, sha256: sha.leak() };
        Model { id: "t", what: "t", files: Vec::leak(vec![file]), derived: &[] }
    }

    #[test]
    fn a_set_folder_or_a_present_database_is_never_fetched_and_one_fetch_is_started_once() {
        let s = State::new();
        assert!(!s.claim("D:/lenses", false), "a set folder wins");
        assert!(!s.claim("", true), "the database is there");
        assert_eq!(s.now(), Fetch::Idle);
        assert!(s.claim("  ", false), "no folder and no database: fetch");
        assert_eq!(s.now(), Fetch::Fetching);
        assert!(!s.claim("", false), "one at a time");
    }

    #[test]
    fn a_file_with_another_fingerprint_is_refused_and_not_tried_again() {
        let (d, s) = (scratch("bad"), State::new());
        assert!(s.claim("", false));
        let db = served(b"<lensdatabase/>", b"something else");
        let e = run(&db, &d, &s, &mut |_, _| true).unwrap_err();
        assert!(e.to_string().contains("sha256"), "{e}");
        assert!(!db.present(&d) && !d.join("a.xml").exists());
        assert_eq!(s.now(), Fetch::Failed);
        assert!(!s.claim("", false), "no loop: the next start tries again");
        assert_eq!(folder_in("", &d, &db), "");
    }

    #[test]
    fn the_fetched_folder_is_read_once_whole_and_a_set_folder_wins() {
        let (d, s) = (scratch("good"), State::new());
        let db = served(b"<lensdatabase/>", b"<lensdatabase/>");
        assert_eq!(folder_in("", &d, &db), "", "nothing fetched yet");
        assert!(s.claim("", false));
        run(&db, &d, &s, &mut |_, _| true).unwrap();
        assert_eq!(s.now(), Fetch::Idle);
        assert_eq!(folder_in(" ", &d, &db), d.to_string_lossy());
        assert_eq!(folder_in("D:/mine", &d, &db), "D:/mine");
    }

    #[test]
    fn every_pinned_file_is_named_once_and_addressed_at_one_commit() {
        assert_eq!(LENSFUN.files.len(), 57, "56 database files and the licence");
        let mut names: Vec<_> = LENSFUN.files.iter().map(|f| f.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 57);
        for f in LENSFUN.files {
            assert!(f.url.unwrap().contains("/4305b30012fc9fff7fe167dafd140116837be698/data/") && f.url.unwrap().ends_with(f.name), "{}", f.name);
            assert!(f.sha256.len() == 64 && f.bytes > 0, "{}", f.name);
        }
        assert_eq!(LENSFUN.total_bytes(), 5_234_635 + 22_240);
    }
}
