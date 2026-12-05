use dhall_derive::*;
use dhall_types::DhallType;

#[test]
fn person_type() {
    #[derive(DhallType)]
    #[allow(dead_code)]
    struct Person {
        age: u64
    }

    assert_eq!(<Person as DhallType>::type_definition(), "{ age : Natural }");
    assert_eq!(<Person as DhallType>::type_name(), "Person");
}
