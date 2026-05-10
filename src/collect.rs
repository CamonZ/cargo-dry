use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use syn::spanned::Spanned;
use syn::{File, ImplItem, Item, ItemFn, ItemImpl};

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
                if let Some((_, nested)) = &m.content {
                    let inner = qualify(type_ctx, &m.ident.to_string());
                    walk_items(file, nested, Some(&inner), out);
                }
            }
            _ => {}
        }
    }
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
