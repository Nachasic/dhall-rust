use dhall_derive::*;
use dhall_types::DhallType;

#[derive(DhallType)]
#[allow(dead_code)]
struct Person {
    age: u64
}

#[derive(DhallType)]
#[allow(dead_code)]
struct Robot {
    uptime: u64
}


#[derive(DhallType)]
#[allow(dead_code)]
enum Role<'a> {
    User,
    Admin { scope: &'a str },
}

#[derive(DhallType)]
#[allow(dead_code)]
struct Account<'a, T: DhallType> {
    role: Role<'a>,
    identity: T,
}

#[test]
fn person_type() {
    assert_eq!(<Person as DhallType>::type_definition(), "let Person : Type = { age : Natural }");
    assert_eq!(<Person as DhallType>::type_name(), "Person");
}

#[test]
fn enum_type() {
    assert_eq!(<Role as DhallType>::type_definition(), "let Role : Type = < User | Admin : { scope : Text } >");
    assert_eq!(<Role as DhallType>::type_name(), "Role");
}

