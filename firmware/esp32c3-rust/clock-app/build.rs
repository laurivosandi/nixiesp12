fn main() {
    // The build ID names the whole firmware, so any crate's source change refreshes it.
    for path in [
        "src",
        "../web",
        "../data",
        "../display-core/src",
        "../clock-c3/src",
        "../clock-host/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    // Reproducible: a clean checkout builds identically from its commit. The build time is
    // SOURCE_DATE_EPOCH if set, else the commit's time; only a modified tree uses "now"
    // and is marked -dirty.
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let revision = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let dirty = git(&["status", "--porcelain", "--", ".."]).is_none_or(|s| !s.is_empty());
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let epoch = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .filter(|e| !e.trim().is_empty());
    let time: u64 = match &epoch {
        Some(epoch) => epoch
            .trim()
            .parse()
            .expect("SOURCE_DATE_EPOCH is not a number"),
        None if !dirty => git(&["log", "-1", "--format=%ct"])
            .and_then(|t| t.parse().ok())
            .unwrap_or_else(now),
        None => now(),
    };
    let suffix = if dirty && epoch.is_none() {
        "-dirty"
    } else {
        ""
    };
    println!("cargo:rustc-env=NIXIE_BUILD_ID={revision}-{time}{suffix}");
    println!("cargo:rustc-env=NIXIE_BUILD_TIME={time}");
    // Ad-hoc builds report their build time as a metric; CI release builds leave it out.
    println!("cargo:rerun-if-env-changed=GITHUB_ACTIONS");
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
        println!("cargo:rustc-env=NIXIE_BUILD_TIMESTAMP={time}");
    }
    // A GitHub Actions build of a release tag reports the tag in `nixie_build_info`.
    println!("cargo:rerun-if-env-changed=GITHUB_REF_TYPE");
    println!("cargo:rerun-if-env-changed=GITHUB_REF_NAME");
    if std::env::var("GITHUB_REF_TYPE").as_deref() == Ok("tag") {
        let tag = std::env::var("GITHUB_REF_NAME").unwrap_or_default();
        // It becomes a metric label: plain tag characters only.
        assert!(
            !tag.is_empty()
                && tag
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+')),
            "unexpected tag name {tag:?}"
        );
        println!("cargo:rustc-env=NIXIE_BUILD_TAG={tag}");
    }
    // Web assets are served gzip-compressed: a third of the size on the wire and in flash.
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    // The page asks for each data file under its content hash, so browsers may cache it.
    let data = ["cities", "countries"].map(|name| {
        let path = std::path::PathBuf::from(format!("../data/{name}.txt"));
        let hash = std::fs::read(&path)
            .unwrap()
            .iter()
            .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ *b as u64).wrapping_mul(0x100_0000_01b3)
            });
        (
            path,
            format!("@{}_VERSION@", name.to_uppercase()),
            format!("{hash:016x}"),
        )
    });
    let web = std::fs::read_dir("../web")
        .unwrap()
        .map(|e| e.unwrap().path());
    for path in web.chain(data.iter().map(|(path, ..)| path.clone())) {
        let mut bytes = std::fs::read(&path).unwrap();
        if path.extension().is_some_and(|e| e == "js") {
            let mut text = String::from_utf8(bytes).unwrap();
            for (_, placeholder, hash) in &data {
                text = text.replace(placeholder, hash);
            }
            bytes = text.into_bytes();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut gz, &bytes).unwrap();
        let name = format!("{}.gz", path.file_name().unwrap().to_str().unwrap());
        std::fs::write(out.join(name), gz.finish().unwrap()).unwrap();
    }
}
