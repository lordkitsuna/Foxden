//! `#[foxden_test_database::test]`: runs `async fn name(pool: PgPool) [-> T]`
//! as a `#[test]` on a fresh database (`foxden_test_database::run`).

use proc_macro::TokenStream;
use quote::quote;
use syn::FnArg;
use syn::ItemFn;

/// Turns `async fn name(pool: PgPool) [-> T] { body }` into a `#[test]`
/// running `body` on its own migrated database.
#[proc_macro_attribute]
pub fn test(attribute: TokenStream, item: TokenStream) -> TokenStream {
    if !attribute.is_empty() {
        return syn::Error::new(
            proc_macro2::Span::call_site(),
            "#[foxden_test_database::test] takes no arguments",
        )
        .to_compile_error()
        .into();
    }
    let function = syn::parse_macro_input!(item as ItemFn);
    expand(&function)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn expand(function: &ItemFn) -> syn::Result<proc_macro2::TokenStream> {
    let signature = &function.sig;
    if signature.asyncness.is_none() {
        return Err(syn::Error::new_spanned(
            signature.fn_token,
            "the test must be async",
        ));
    }
    let mut inputs = signature.inputs.iter();
    let (Some(FnArg::Typed(pool)), None) = (inputs.next(), inputs.next()) else {
        return Err(syn::Error::new_spanned(
            &signature.inputs,
            "expected one argument: the pool",
        ));
    };
    let pattern = &pool.pat;
    let pool_type = &pool.ty;
    let attributes = &function.attrs;
    let name = &signature.ident;
    let output = &signature.output;
    let body = &function.block;
    let path = format!("{name}");
    Ok(quote! {
        #[test]
        #(#attributes)*
        fn #name() #output {
            ::foxden_test_database::run(
                ::core::concat!(::core::module_path!(), "::", #path),
                |#pattern: #pool_type| async move #body,
            )
        }
    })
}
