extern crate dhall_types;
extern crate proc_macro;
extern crate proc_macro2;
extern crate quote;
extern crate syn;

use proc_macro::TokenStream;
use quote::quote;
use syn::{
    parse_macro_input, Data, DataEnum, DataUnion, DeriveInput, Fields,
    FieldsNamed, Ident,
};

fn dhall_type_name_impl(name_str: &str) -> proc_macro2::TokenStream {
    quote! {
        fn type_name() -> ::dhall_types::__private::string::String {
            ::dhall_types::__private::format!("{}", #name_str)               
        }
    }
}

fn dhall_type_for_struct_unit(name: &Ident) -> proc_macro2::TokenStream {
    let name_str = name.to_string();
    let name_impl = dhall_type_name_impl(&name_str);

    quote! {
        impl ::dhall_types::DhallType for #name {
            fn type_definition() -> ::dhall_types::__private::string::String {
                ::dhall_types::__private::String::from("{}")
            }
            #name_impl
        }
    }
}

fn dhall_type_for_struct_named(
    name: &Ident,
    fields: &FieldsNamed,
) -> proc_macro2::TokenStream {
    let name_str = name.to_string();
    let name_impl = dhall_type_name_impl(&name_str);
    let fields_processed = fields.named.iter().map( |field| {
        // Field identifiers are always safe to unwrap inside named structs
        let field_name = &field.ident.clone().unwrap();
        let field_name_str = field_name.to_string();
        let ty = &field.ty;

        quote! { ::dhall_types::__private::format!("{} : {}", #field_name_str, <#ty as ::dhall_types::DhallType>::type_name()) }
    } );
    let type_definition = quote! { 
        fn type_definition() -> ::dhall_types::__private::string::String {
            let fields = ::dhall_types::__private::vec![ #(#fields_processed),* ];
            ::dhall_types::__private::format!("{{ {} }}", fields.join(", "))
        }
    };
    quote! {
        impl ::dhall_types::DhallType for #name {
            #type_definition
            #name_impl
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
        Data::Struct(data_struct) => match &data_struct.fields {
            Fields::Unit => dhall_type_for_struct_unit(name),
            Fields::Named(fields) => dhall_type_for_struct_named(name, fields),
            Fields::Unnamed(_) => unimplemented!(),
        },
        Data::Enum(data_enum) => handle_enum(name, data_enum),
        Data::Union(data_union) => handle_union(name, data_union),
    })
}
