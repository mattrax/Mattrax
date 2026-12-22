//! Derives for `mttx-machine`. Generated code names the runtime crate as
//! `::mttx_machine`, so `mttx-machine` re-exports these and aliases itself.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Data, DeriveInput, Fields, LitStr, parse_macro_input};

/// Implements `::mttx_machine::Kind`, returning each variant's name. Works on
/// enums with unit, tuple and struct variants, and on generic enums.
#[proc_macro_derive(Kind)]
pub fn derive_kind(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    kind(&input)
        .unwrap_or_else(|error| error.to_compile_error())
        .into()
}

/// Implements the stored encoding of an enum whose variants are all unit
/// variants: `STORED`, `as_str`, `parse` and `check_list`. Values are the
/// snake_case variant names, or the `#[stored(rename = "…")]` value.
///
/// Variant data doesn't go in this column; it goes in the row's data column,
/// so `parse` never has to invent data.
#[proc_macro_derive(StoredState, attributes(stored))]
pub fn derive_stored_state(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    stored_state(&input)
        .unwrap_or_else(|error| error.to_compile_error())
        .into()
}

fn kind(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "`Kind` can only be derived for enums",
        ));
    };
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let arms = data.variants.iter().map(|variant| {
        let ident = &variant.ident;
        let label = ident.to_string();
        let pattern = match &variant.fields {
            Fields::Named(_) => quote!(#name::#ident { .. }),
            Fields::Unnamed(_) => quote!(#name::#ident(..)),
            Fields::Unit => quote!(#name::#ident),
        };
        quote!(#pattern => #label)
    });
    Ok(quote! {
        impl #impl_generics ::mttx_machine::Kind for #name #ty_generics #where_clause {
            fn kind(&self) -> &'static str {
                match self {
                    #(#arms,)*
                }
            }
        }
    })
}

fn stored_state(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "`StoredState` can only be derived for enums",
        ));
    };
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &input.generics,
            "`StoredState` doesn't support generic enums",
        ));
    }

    let mut idents = Vec::new();
    let mut values = Vec::<String>::new();
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(syn::Error::new_spanned(
                variant,
                "`StoredState` variants must be unit variants; variant data belongs in the row's data column",
            ));
        }
        let mut value = snake_case(&variant.ident.to_string());
        for attr in variant
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("stored"))
        {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("rename") {
                    let literal: LitStr = meta.value()?.parse()?;
                    value = literal.value();
                    Ok(())
                } else {
                    Err(meta.error("expected `rename = \"…\"`"))
                }
            })?;
        }
        if values.contains(&value) {
            return Err(syn::Error::new_spanned(
                variant,
                format!("stored value \"{value}\" is used by more than one variant"),
            ));
        }
        idents.push(variant.ident.clone());
        values.push(value);
    }

    let name = &input.ident;
    Ok(quote! {
        impl #name {
            /// Every stored value, in declaration order.
            pub const STORED: &'static [&'static str] = &[#(#values),*];

            /// The stored value of this variant.
            pub fn as_str(&self) -> &'static str {
                match self {
                    #(Self::#idents => #values,)*
                }
            }

            /// The variant a stored value names, or `None` for any other value.
            pub fn parse(value: &str) -> ::core::option::Option<Self> {
                match value {
                    #(#values => ::core::option::Option::Some(Self::#idents),)*
                    _ => ::core::option::Option::None,
                }
            }

            /// The values as a SQL `CHECK (… IN (…))` list, for a column constraint.
            pub fn check_list() -> ::std::string::String {
                Self::STORED
                    .iter()
                    .map(|value| ::std::format!("'{value}'"))
                    .collect::<::std::vec::Vec<_>>()
                    .join(", ")
            }
        }
    })
}

fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (index, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if index > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}
