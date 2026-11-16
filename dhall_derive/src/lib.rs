extern crate proc_macro;
extern crate syn;
extern crate quote;
extern crate dhall_engine;
extern crate proc_macro2;

use proc_macro::{TokenStream, Literal};
use syn::{
    parse_macro_input,
    Data,
    DeriveInput,
    Ident,
    Fields,
    FieldsNamed,
    FieldsUnnamed,
    DataEnum,
    DataUnion
};
use quote::quote;
use dhall_engine::{
    ir::*,
    conv::*,
};

fn handle_struct_unit(name: &Ident) -> proc_macro2::TokenStream {
    quote! {
        impl DhallType for #name {
            fn dhall_dype() -> String {
                format!("{} : Type = {{}}", stringify!(#name))
            }
        }
    }
}

fn handle_struct_named(name: &Ident, fields: &FieldsNamed) -> proc_macro2::TokenStream {
    let fields_processed = fields.named.iter().map( |field| {
        let field_name = &field.ident;
        let ty = &field.ty;

        quote! { format!("{} : {}", stringify!(#field_name), #ty::dhall_dype()) }
    } );
    quote! {
        impl DhallType for #name {
            fn dhall_dype() -> String {
                let fields = vec![ #(#fields_processed),* ];
                format!("{} : Type = {{ {} }}", stringify!(#name), fields.join(", "))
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

#[proc_macro_derive(Dhall)]
pub fn derive_dhall(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let name = &input.ident;
    let name_literal = Literal::string(&name.to_string());

    let derived = match &input.data {
        Data::Struct(data_struct) => {
            match &data_struct.fields {
                Fields::Unit => handle_struct_unit(name),
                Fields::Named(fields) => handle_struct_named(name, fields),
                Fields::Unnamed(_) => unimplemented!()
            }
        }
        Data::Enum(data_enum) => {
            handle_enum(name, data_enum)
        }
        Data::Union(data_union) => {
            handle_union(name, data_union)
        }
    };

    TokenStream::from(quote! {
    })
}
