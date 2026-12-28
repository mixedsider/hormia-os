//! Pure cognition modules. Runtime dependencies stay outside this layer.

pub mod kernel;
pub mod memory;
pub mod motivation;

#[cfg(test)]
#[test]
fn cognition_modules_are_independent() {
    use crate::cognition::{kernel, memory, motivation};
    assert_eq!(
        [kernel::MODULE, motivation::MODULE, memory::MODULE],
        [
            concat!(module_path!(), "::kernel"),
            concat!(module_path!(), "::motivation"),
            concat!(module_path!(), "::memory")
        ]
    );
}
