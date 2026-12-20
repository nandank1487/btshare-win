// Zero-dependency release/build hook.
// Kept minimal so builds work identically on Windows and when cross-compiling.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
