use dhall_derive::*;
use dhall_types::DhallType;

#[derive(DhallType)]
pub struct Person {
    pub age: u64
}

#[test]
fn person_type() {
    assert_eq!(<Person as DhallType>::dhall_type(), "Person : Type = { age : Natural }")
}
