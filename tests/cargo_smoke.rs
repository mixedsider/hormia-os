#![forbid(unsafe_code)]

#[test]
fn cargo_built_binary() {
    assert!(std::path::Path::new(env!("CARGO_BIN_EXE_hormia-os")).is_file());
}
