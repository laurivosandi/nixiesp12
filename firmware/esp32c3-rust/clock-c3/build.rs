fn main() {
    println!("cargo:rustc-link-arg=-Tlinkall.x");
    let map = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("clock-c3.map");
    println!("cargo:rustc-link-arg=-Map={}", map.display());
    let guard = map.with_file_name("minimum-stack.x");
    std::fs::write(
        &guard,
        "ASSERT(SIZEOF(.stack) >= 24K, \"Clock requires at least 24 KiB main stack\");\n",
    )
    .unwrap();
    println!("cargo:rustc-link-arg=-T{}", guard.display());
}
