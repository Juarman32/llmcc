//! `#[command]` de la cuña de Tauri para `llmcc-server`.
//!
//! Deja la función tal cual y añade al lado `__cmd_<nombre>(app, args)`, que
//! saca cada argumento del JSON (con la clave en camelCase, como hace Tauri),
//! pasa el estado (`State<'_, T>`) y el `AppHandle`, y devuelve el resultado
//! en JSON. Así `llmcc-server` usa los mismos comandos que la app de escritorio.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{FnArg, ItemFn, Pat, Type, parse_macro_input};

fn camel(s: &str) -> String {
    let s = s.trim_start_matches('_');
    let mut out = String::new();
    let mut up = false;
    for c in s.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn last_segment(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(p) => p.path.segments.last(),
        _ => None,
    }
}

#[proc_macro_attribute]
pub fn command(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let f = parse_macro_input!(item as ItemFn);
    let name = &f.sig.ident;
    let wrapper = format_ident!("__cmd_{}", name);
    let mut lets = Vec::new();
    let mut call = Vec::new();
    for (i, a) in f.sig.inputs.iter().enumerate() {
        let FnArg::Typed(pt) = a else { continue };
        let var = format_ident!("__a{}", i);
        let ty = &*pt.ty;
        let seg = last_segment(ty);
        match seg.map(|s| s.ident.to_string()).as_deref() {
            Some("State") => {
                let inner = match &seg.unwrap().arguments {
                    syn::PathArguments::AngleBracketed(ab) => ab
                        .args
                        .iter()
                        .find_map(|g| match g {
                            syn::GenericArgument::Type(t) => Some(t.clone()),
                            _ => None,
                        })
                        .expect("State<'_, T>"),
                    _ => panic!("State<'_, T>"),
                };
                lets.push(quote! { let #var = ::tauri::Manager::state::<#inner>(&__app); });
            }
            Some("AppHandle") => lets.push(quote! { let #var = __app.clone(); }),
            _ => {
                let key = match &*pt.pat {
                    Pat::Ident(id) => camel(&id.ident.to_string()),
                    _ => panic!("argumento sin nombre"),
                };
                lets.push(quote! { let #var: #ty = ::tauri::__arg(&__args, #key)?; });
            }
        }
        call.push(quote! { #var });
    }
    let invoke = if f.sig.asyncness.is_some() {
        quote! { #name(#(#call),*).await }
    } else {
        quote! { #name(#(#call),*) }
    };
    quote! {
        #f

        #[allow(dead_code, non_snake_case, unused_variables, clippy::all)]
        pub(crate) async fn #wrapper(
            __app: ::tauri::AppHandle,
            __args: ::tauri::__Json,
        ) -> ::std::result::Result<::tauri::__Json, ::std::string::String> {
            #[allow(unused_imports)]
            use ::tauri::{__RetPlain as _, __RetResult as _};
            #(#lets)*
            let __r = #invoke;
            ::tauri::__Ret(__r).__conv()
        }
    }
    .into()
}
