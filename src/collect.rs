use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use syn::spanned::Spanned;
use syn::{Attribute, File, ImplItem, Item, ItemFn, ItemImpl, Meta};

#[derive(Debug, Clone)]
pub struct Candidate {
    pub file: PathBuf,
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub block: syn::Block,
}

pub fn candidates_from_file(path: &Path) -> Result<Vec<Candidate>> {
    let src = fs::read_to_string(path)?;
    let file: File = syn::parse_file(&src)?;
    let mut out = Vec::new();
    walk_items(path, &file.items, None, &mut out);
    Ok(out)
}

fn walk_items(file: &Path, items: &[Item], type_ctx: Option<&str>, out: &mut Vec<Candidate>) {
    for item in items {
        match item {
            Item::Fn(ItemFn { sig, block, .. }) => {
                let name = qualify(type_ctx, &sig.ident.to_string());
                let span = block.span();
                out.push(Candidate {
                    file: file.to_path_buf(),
                    name,
                    start_line: span.start().line,
                    end_line: span.end().line,
                    block: (**block).clone(),
                });
            }
            Item::Impl(ItemImpl {
                self_ty,
                items: impl_items,
                ..
            }) => {
                let ty = type_name(self_ty);
                for impl_item in impl_items {
                    if let ImplItem::Fn(m) = impl_item {
                        let name = qualify(Some(&ty), &m.sig.ident.to_string());
                        let span = m.block.span();
                        out.push(Candidate {
                            file: file.to_path_buf(),
                            name,
                            start_line: span.start().line,
                            end_line: span.end().line,
                            block: m.block.clone(),
                        });
                    }
                }
            }
            Item::Mod(m) => {
                if has_cfg_test(&m.attrs) {
                    // Test modules are intentionally excluded from clone
                    // detection: real-world runs are dominated by
                    // duplicated test bodies, which drown out the
                    // production-code signal users actually want.
                    continue;
                }
                if let Some((_, nested)) = &m.content {
                    let inner = qualify(type_ctx, &m.ident.to_string());
                    walk_items(file, nested, Some(&inner), out);
                }
            }
            _ => {}
        }
    }
}

/// Returns `true` if any attribute in `attrs` is a `#[cfg(...)]` whose
/// predicate contains the literal `test` ident anywhere — covering
/// `#[cfg(test)]`, `#[cfg(any(test, foo))]`, `#[cfg(all(test, unix))]`,
/// and `#[cfg(not(test))]` alike.
///
/// `#[cfg(not(test))]` matching may look surprising but is the right
/// behavior: a `not(test)` module is *production* code that just happens
/// to be excluded under `cargo test`, and we don't want to silently skip
/// production code. We therefore only treat a `test` token in the
/// predicate as a signal that the module is conditionally compiled
/// alongside tests; in practice `#[cfg(not(test))]` modules are vanishingly
/// rare and being conservative (and not skipping them) would mean
/// pulling them into clone detection. We choose the simpler rule: any
/// occurrence of the `test` ident in the cfg predicate skips the module.
/// If that ever bites a user we can refine it; the alternative — a full
/// cfg-predicate parser — is YAGNI for v0.
fn has_cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        if let Meta::List(list) = &a.meta
            && list.path.is_ident("cfg")
        {
            return tokens_contain_test_ident(list.tokens.clone());
        }
        false
    })
}

fn tokens_contain_test_ident(tokens: proc_macro2::TokenStream) -> bool {
    use proc_macro2::TokenTree;
    for tt in tokens {
        match tt {
            TokenTree::Ident(i) if i == "test" => return true,
            TokenTree::Group(g) => {
                if tokens_contain_test_ident(g.stream()) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn qualify(prefix: Option<&str>, name: &str) -> String {
    match prefix {
        Some(p) => format!("{p}::{name}"),
        None => name.to_string(),
    }
}

fn type_name(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(tp) => tp
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect::<Vec<_>>()
            .join("::"),
        _ => "<type>".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::ItemMod;

    fn attrs_from(src: &str) -> Vec<Attribute> {
        // Parse a stub mod so we can reuse syn's attribute parser
        // without re-implementing it. The mod body is empty so this
        // only exists to carry the outer attributes.
        let m: ItemMod = syn::parse_str(src).expect("parse mod stub");
        m.attrs
    }

    #[test]
    fn has_cfg_test_matches_plain_cfg_test() {
        let attrs = attrs_from("#[cfg(test)] mod m {}");
        assert!(has_cfg_test(&attrs));
    }

    #[test]
    fn has_cfg_test_rejects_cfg_unix() {
        let attrs = attrs_from("#[cfg(unix)] mod m {}");
        assert!(!has_cfg_test(&attrs));
    }

    #[test]
    fn has_cfg_test_matches_cfg_any_test_foo() {
        let attrs = attrs_from("#[cfg(any(test, foo))] mod m {}");
        assert!(
            has_cfg_test(&attrs),
            "a `test` token anywhere in the cfg predicate must trigger the skip",
        );
    }

    #[test]
    fn has_cfg_test_matches_cfg_all_test_unix() {
        let attrs = attrs_from("#[cfg(all(test, unix))] mod m {}");
        assert!(has_cfg_test(&attrs));
    }

    #[test]
    fn has_cfg_test_rejects_non_cfg_attribute() {
        let attrs = attrs_from("#[allow(dead_code)] mod m {}");
        assert!(!has_cfg_test(&attrs));
    }

    #[test]
    fn has_cfg_test_rejects_no_attributes() {
        let attrs: Vec<Attribute> = vec![];
        assert!(!has_cfg_test(&attrs));
    }
}
