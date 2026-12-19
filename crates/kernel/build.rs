fn main() {
    let root = env!("CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-changed=kernel.ld");
    println!("cargo:rustc-link-arg=-T{root}/kernel.ld");
    println!("cargo:rustc-link-arg=--oformat=binary");
}
