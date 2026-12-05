extern crate dhall_types;
extern crate proc_macro;
extern crate proc_macro2;
extern crate quote;
extern crate syn;

use proc_macro::TokenStream;
use quote::{
    quote,
    format_ident,
};
use syn::{
    parse_macro_input, Data, DataEnum, DeriveInput, Fields,
    FieldsNamed, Ident, TypeGenerics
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

fn dhall_type_for_struct_named<'a>(
    name: &Ident,
    fields: &FieldsNamed,
    _generics: &TypeGenerics<'a>,
) -> proc_macro2::TokenStream {
    let fields_processed = fields.named.iter().map( |field| {
        // Field identifiers are always safe to unwrap inside named structs
        let field_name = &field.ident.clone().unwrap();
        let field_name_str = field_name.to_string();
        let ty = &field.ty;

        quote! { ::dhall_types::__private::format!("{} : {}", #field_name_str, <#ty as ::dhall_types::DhallType>::type_name()) }
    } );
    let name_str = name.to_string();

    quote! { 
        fn type_definition() -> ::dhall_types::__private::string::String {
            let fields = ::dhall_types::__private::vec![ #(#fields_processed),* ];
            ::dhall_types::__private::format!("let {} : Type = {{ {} }}", #name_str, fields.join(", "))
        }
    }
}

fn dhall_type_for_enum(name: &Ident, data: &DataEnum, _generics: &TypeGenerics) -> proc_macro2::TokenStream {
    let arms_processed = data.variants.iter().map( |variant| {
        let variant_ident = &variant.ident;
        let variant_name_str = variant_ident.to_string();
        match &variant.fields {
            Fields::Unit => quote! { 
                ::dhall_types::__private::string::String::from(#variant_name_str)
            },
            Fields::Named(named_fields) => {
                let fields_processed = named_fields.named.iter().map(| field | {
                    let field_name = &field.ident.clone().unwrap();
                    let field_name_str = &field_name.to_string();
                    let ty = &field.ty;

                    quote! { ::dhall_types::__private::format!("{} : {}", #field_name_str, <#ty as ::dhall_types::DhallType>::type_name()) }
                });
                let fields_ident = format_ident!("{variant_name_str}_fields");

                quote! {{
                    let #fields_ident = ::dhall_types::__private::vec![ #(#fields_processed),* ];
                    ::dhall_types::__private::format!("{} : {{ {} }}", #variant_name_str, #fields_ident.join(", "))
                }}
            },
            Fields::Unnamed(_) => unimplemented!(),
        }
    } );
    let name_str = name.to_string();

    quote! {
        fn type_definition() -> ::dhall_types::__private::string::String {
            let arms = ::dhall_types::__private::vec![ #(#arms_processed),* ];
            ::dhall_types::__private::format!("let {} : Type = < {} >", #name_str,  arms.join(" | "))
        }
    }
}

#[proc_macro_derive(DhallType)]
pub fn derive_dhall_type(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let (impl_generics, ty_generics, _) = input.generics.split_for_impl();
    let name = &input.ident;
    let name_impl = dhall_type_name_impl(&name.to_string());
    let type_definition = match &input.data {
        Data::Struct(data_struct) => match &data_struct.fields {
            Fields::Unit => dhall_type_for_struct_unit(name),
            Fields::Named(fields) => dhall_type_for_struct_named(name, fields, &ty_generics),
            Fields::Unnamed(_) => unimplemented!(),
        },
        Data::Enum(data_enum) => dhall_type_for_enum(name, data_enum, &ty_generics),
        Data::Union(_) => unimplemented!(),
    };

    TokenStream::from(quote!{
        impl #impl_generics ::dhall_types::DhallType for #name #ty_generics {
            #type_definition
            #name_impl
        }
    })
}
