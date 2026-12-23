fn main() {
    // `unrar_sys` calls Windows registry/token/crypto APIs without emitting advapi32 itself.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-lib=advapi32");
    }
}
