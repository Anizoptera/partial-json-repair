//! `#[derive(AzaJsonRecover)]`: a type's JSON Schema, built from its fields, for typed recovery
//! with `partial-json-repair` (use it through that crate's `derive` feature).
//!
//! The derive emits only a schema; recovery, validation and projection stay in the core's one
//! schema engine, so a derived type and a runtime schema can never disagree about the same shape.
//! It reads the serde attributes that change a type's JSON shape (`rename`, `rename_all`, `default`,
//! `skip`, `deny_unknown_fields`), so adding it beside an existing `Deserialize` needs no new
//! annotations; `#[recover(...)]` takes the same keys plus `required`.

#![forbid(unsafe_code)]

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::quote;
use syn::meta::ParseNestedMeta;
use syn::{Data, DeriveInput, Fields, LitStr, Token, Type, parse_macro_input};

/// Implements `AzaJsonRecover` from the type's fields; see the crate documentation.
#[proc_macro_derive(AzaJsonRecover, attributes(recover))]
pub fn derive(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

#[derive(Default)]
struct Attrs {
    rename: Option<String>,
    rename_all: Option<String>,
    default: bool,
    skip: bool,
    required: bool,
    deny_unknown_fields: bool,
    atomic: bool,
    gate: bool,
}

/// Which item an attribute sits on: a `recover` key with no effect there is a compile error,
/// so a misplaced key never passes silently. Serde keys are serde's to police.
#[derive(Clone, Copy)]
enum Place {
    Container,
    Field,
    Variant,
}

impl Place {
    fn accepts(self, key: &str) -> bool {
        match self {
            Self::Container => matches!(
                key,
                "rename" | "rename_all" | "default" | "deny_unknown_fields"
            ),
            Self::Field => matches!(
                key,
                "rename" | "default" | "skip" | "required" | "atomic" | "gate"
            ),
            Self::Variant => matches!(key, "rename" | "skip"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Container => "a type",
            Self::Field => "a field",
            Self::Variant => "a variant",
        }
    }
}

fn attrs(list: &[syn::Attribute], place: Place) -> syn::Result<Attrs> {
    let mut out = Attrs::default();
    for attr in list {
        let ours = attr.path().is_ident("recover");
        if !ours && !attr.path().is_ident("serde") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            let key = meta.path.get_ident().map(ToString::to_string).unwrap_or_default();
            let known = matches!(
                key.as_str(),
                "rename" | "rename_all" | "default" | "skip" | "required" | "atomic" | "gate" | "deny_unknown_fields"
            );
            if ours && known && !place.accepts(&key) {
                return Err(meta.error(format!("`{key}` has no effect on {}", place.name())));
            }
            match key.as_str() {
                "rename" => out.rename = deserialize_name(&meta)?.or(out.rename.take()),
                "rename_all" => out.rename_all = deserialize_name(&meta)?.or(out.rename_all.take()),
                "default" => {
                    out.default = true;
                    skip_value(&meta)?;
                }
                "skip" | "skip_deserializing" => out.skip = true,
                "deny_unknown_fields" => out.deny_unknown_fields = true,
                "required" if ours => out.required = true,
                "atomic" if ours => out.atomic = true,
                "gate" if ours => out.gate = true,
                _ if ours => {
                    return Err(meta.error(
                        "unknown recover attribute; expected rename, rename_all, default, skip, required, atomic, gate or deny_unknown_fields",
                    ));
                }
                // Every other serde key changes conversion, not the JSON shape.
                _ => skip_value(&meta)?,
            }
            Ok(())
        })?;
    }
    Ok(out)
}

/// `rename = "x"`, or the `deserialize` half of `rename(serialize = "..", deserialize = "..")`:
/// the input is what gets deserialized, so only that name describes it.
fn deserialize_name(meta: &ParseNestedMeta<'_>) -> syn::Result<Option<String>> {
    if meta.input.peek(Token![=]) {
        return Ok(Some(meta.value()?.parse::<LitStr>()?.value()));
    }
    let mut name = None;
    meta.parse_nested_meta(|inner| {
        if inner.path.is_ident("deserialize") {
            name = Some(inner.value()?.parse::<LitStr>()?.value());
        } else {
            skip_value(&inner)?;
        }
        Ok(())
    })?;
    Ok(name)
}

fn skip_value(meta: &ParseNestedMeta<'_>) -> syn::Result<()> {
    if meta.input.peek(Token![=]) {
        meta.value()?.parse::<syn::Expr>()?;
    } else if meta.input.peek(syn::token::Paren) {
        meta.parse_nested_meta(|inner| skip_value(&inner))?;
    }
    Ok(())
}

/// serde's `rename_all` rules. `lowercase`/`UPPERCASE` change the raw name (a field keeps its
/// underscores); the others re-join its words, split at `_` and at lower-to-upper boundaries.
fn renamed(name: &str, rule: Option<&str>) -> syn::Result<String> {
    let Some(rule) = rule else {
        return Ok(name.to_owned());
    };
    let mut words: Vec<String> = Vec::new();
    for part in name.split('_').filter(|part| !part.is_empty()) {
        let mut word = String::new();
        let mut previous_lower = false;
        for c in part.chars() {
            if c.is_uppercase() && previous_lower {
                words.push(core::mem::take(&mut word));
            }
            previous_lower = c.is_lowercase() || c.is_ascii_digit();
            word.push(c);
        }
        words.push(word);
    }
    let lower = |w: &String| w.to_lowercase();
    let capital = |w: &String| {
        let mut chars = w.chars();
        chars.next().map_or_else(String::new, |first| {
            first
                .to_uppercase()
                .chain(chars.flat_map(char::to_lowercase))
                .collect()
        })
    };
    Ok(match rule {
        "lowercase" => name.to_lowercase(),
        "UPPERCASE" => name.to_uppercase(),
        "PascalCase" => words.iter().map(capital).collect(),
        "camelCase" => words
            .iter()
            .enumerate()
            .map(|(at, w)| if at == 0 { lower(w) } else { capital(w) })
            .collect(),
        "snake_case" => words.iter().map(lower).collect::<Vec<_>>().join("_"),
        "SCREAMING_SNAKE_CASE" => words
            .iter()
            .map(|w| w.to_uppercase())
            .collect::<Vec<_>>()
            .join("_"),
        "kebab-case" => words.iter().map(lower).collect::<Vec<_>>().join("-"),
        "SCREAMING-KEBAB-CASE" => words
            .iter()
            .map(|w| w.to_uppercase())
            .collect::<Vec<_>>()
            .join("-"),
        other => {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!("unknown rename_all rule `{other}`"),
            ));
        }
    })
}

fn is_option(ty: &Type) -> bool {
    matches!(ty, Type::Path(path) if path.qself.is_none()
        && path.path.segments.last().is_some_and(|segment| segment.ident == "Option"))
}

fn expand(input: &DeriveInput) -> syn::Result<Tokens> {
    let container = attrs(&input.attrs, Place::Container)?;
    let krate = quote!(::partial_json_repair);
    let body = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => {
                let mut fields = Vec::new();
                let mut gates = Vec::new();
                for field in &named.named {
                    let field_attrs = attrs(&field.attrs, Place::Field)?;
                    if field_attrs.skip {
                        continue;
                    }
                    let ident = field
                        .ident
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default();
                    let ident = ident.strip_prefix("r#").unwrap_or(&ident).to_owned();
                    let key = match field_attrs.rename {
                        Some(key) => key,
                        None => renamed(&ident, container.rename_all.as_deref())?,
                    };
                    let ty = &field.ty;
                    // serde fills a missing `Option` with `None` and a `default` field with its
                    // default, so only other fields are required; `required` overrides that.
                    let required = field_attrs.required
                        || !(field_attrs.default || container.default || is_option(ty));
                    let mut schema = quote!(<#ty as #krate::AzaJsonRecover>::json_schema(defs));
                    if field_attrs.atomic {
                        schema = quote!(#krate::AzaJsonSchemaDefs::atomic(#schema));
                    }
                    if field_attrs.gate {
                        gates.push(key.clone());
                    }
                    fields.push(quote!((#key, #schema, #required)));
                }
                let closed = container.deny_unknown_fields;
                quote!(#krate::AzaJsonSchemaDefs::gated(
                    #krate::AzaJsonSchemaDefs::object([#(#fields),*], #closed),
                    [#(#gates),*],
                ))
            }
            // serde reads a newtype struct as its inner value.
            Fields::Unnamed(unnamed) if unnamed.unnamed.len() == 1 => {
                let ty = unnamed.unnamed.first().map(|field| &field.ty);
                quote!(<#ty as #krate::AzaJsonRecover>::json_schema(defs))
            }
            Fields::Unit => quote!(#krate::AzaJsonSchemaDefs::null()),
            Fields::Unnamed(_) => {
                return Err(syn::Error::new_spanned(
                    &input.ident,
                    "AzaJsonRecover supports named-field, newtype and unit structs",
                ));
            }
        },
        Data::Enum(data) => {
            let mut names = Vec::new();
            for variant in &data.variants {
                if !matches!(variant.fields, Fields::Unit) {
                    return Err(syn::Error::new_spanned(
                        variant,
                        "AzaJsonRecover supports enums of unit variants; derive the schema of a data-carrying enum by hand",
                    ));
                }
                let variant_attrs = attrs(&variant.attrs, Place::Variant)?;
                if variant_attrs.skip {
                    continue;
                }
                names.push(match variant_attrs.rename {
                    Some(name) => name,
                    None => renamed(&variant.ident.to_string(), container.rename_all.as_deref())?,
                });
            }
            quote!(#krate::AzaJsonSchemaDefs::enumeration([#(#names),*]))
        }
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                &input.ident,
                "AzaJsonRecover does not support unions",
            ));
        }
    };
    let name = &input.ident;
    let mut generics = input.generics.clone();
    for param in generics.type_params_mut() {
        param.bounds.push(syn::parse_quote!(#krate::AzaJsonRecover));
    }
    let (impl_generics, type_generics, where_clause) = generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #krate::AzaJsonRecover for #name #type_generics #where_clause {
            fn json_schema(defs: &mut #krate::AzaJsonSchemaDefs) -> #krate::AzaJsonDocument<'static> {
                defs.define::<Self>(|defs| #body)
            }
        }
    })
}

/// Misuse fails at compile time with a message naming the fix (D15: an attribute with no effect is
/// a compile error). Called through `expand` directly: the same code the macro runs, with no
/// compile-fail harness.
#[cfg(test)]
mod misuse {
    use super::expand;
    use syn::parse_quote;

    fn error(input: syn::DeriveInput) -> String {
        expand(&input)
            .expect_err("misuse must not expand")
            .to_string()
    }

    #[test]
    fn an_unknown_key_names_the_accepted_ones() {
        let message = error(parse_quote!(
            struct A {
                #[recover(renam = "b")]
                a: u8,
            }
        ));
        assert!(message.contains("expected rename"), "{message}");
    }

    #[test]
    fn an_unknown_rename_all_rule_is_named() {
        let message = error(parse_quote!(
            #[recover(rename_all = "snake")]
            struct A {
                a: u8,
            }
        ));
        assert!(message.contains("`snake`"), "{message}");
    }

    #[test]
    fn unsupported_shapes_are_refused() {
        assert!(
            error(parse_quote!(
                struct A(u8, u8);
            ))
            .contains("named-field")
        );
        assert!(
            error(parse_quote!(
                enum A {
                    B(u8),
                }
            ))
            .contains("unit variants")
        );
        assert!(error(parse_quote!(union A { a: u8 })).contains("unions"));
    }

    #[test]
    fn a_field_attribute_on_the_container_is_refused() {
        assert!(
            error(parse_quote!(
                #[recover(atomic)]
                struct A {
                    a: u8,
                }
            ))
            .contains("has no effect")
        );
        assert!(
            error(parse_quote!(
                #[recover(required)]
                struct A {
                    a: u8,
                }
            ))
            .contains("has no effect")
        );
    }

    #[test]
    fn a_container_attribute_on_a_field_is_refused() {
        assert!(
            error(parse_quote!(
                struct A {
                    #[recover(rename_all = "camelCase")]
                    a: u8,
                }
            ))
            .contains("has no effect")
        );
        assert!(
            error(parse_quote!(
                struct A {
                    #[recover(deny_unknown_fields)]
                    a: u8,
                }
            ))
            .contains("has no effect")
        );
    }
}
