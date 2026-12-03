extern crate proc_macro;
extern crate syn;
extern crate quote;
extern crate dhall_types;
extern crate proc_macro2;

use proc_macro::{TokenStream};
use syn::{
    parse_macro_input,
    Data,
    DeriveInput,
    Ident,
    Fields,
    FieldsNamed,
    DataEnum,
    DataUnion
};
use quote::quote;

fn dhall_type_for_struct_unit(name: &Ident) -> proc_macro2::TokenStream {
    let name_str = name.to_string();

    quote! {
        impl ::dhall_types::DhallType for #name {
            fn dhall_type() -> ::dhall_types::__private::string::String {
                ::dhall_types::__private::format!("{} : Type = {{}}", #name_str)
            }
        }
    }
}

fn dhall_type_for_struct_named(name: &Ident, fields: &FieldsNamed) -> proc_macro2::TokenStream {
    let name_str = name.to_string();
    let fields_processed = fields.named.iter().map( |field| {
        // Field identifiers are always safe to unwrap inside named structs
        let field_name = &field.ident.clone().unwrap();
        let field_name_str = field_name.to_string();
        let ty = &field.ty;

        quote! { ::dhall_types::__private::format!("{} : {}", #field_name_str, <#ty as ::dhall_types::DhallType>::dhall_type()) }
    } );
    quote! {
        impl ::dhall_types::DhallType for #name {
            fn dhall_type() -> ::dhall_types::__private::string::String {
                let fields = ::dhall_types::__private::vec![ #(#fields_processed),* ];
                ::dhall_types::__private::format!("{} : Type = {{ {} }}", #name_str, fields.join(", "))
            }
        }
    }
}

fn handle_enum(name: &Ident, data: &DataEnum) -> proc_macro2::TokenStream {
    unimplemented!()
}

fn handle_union(name: &Ident, data: &DataUnion) -> proc_macro2::TokenStream {
    unimplemented!()
}

#[proc_macro_derive(DhallType)]
pub fn derive_dhall_type(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let name = &input.ident;

    TokenStream::from(match &input.data {
        Data::Struct(data_struct) => {
            match &data_struct.fields {
                Fields::Unit => dhall_type_for_struct_unit(name),
                Fields::Named(fields) => dhall_type_for_struct_named(name, fields),
                Fields::Unnamed(_) => unimplemented!()
            }
        }
        Data::Enum(data_enum) => {
            handle_enum(name, data_enum)
        }
        Data::Union(data_union) => {
            handle_union(name, data_union)
        }
    })
}
