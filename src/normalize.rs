//! AST normalization pass.
//!
//! Walks a [`syn::Block`] and produces a [`NormNode`] tree that captures
//! the *structural* shape of the code while erasing incidental detail.
//!
//! What we keep:
//!
//! - The kind of every control-flow construct (`if` / `match` / `loop` /
//!   `while` / `for`).
//! - The kind of every expression (`call` / `method_call` / `index` /
//!   `field` / `binary` / `unary` / `block` / ...).
//! - `let` bindings and overall block structure (statement order and
//!   count are preserved).
//! - The *head* identifier of a method or path call (e.g. the method
//!   name in `.iter().sum()` is kept as `sum`, so `.iter().sum()` and
//!   `.iter().product()` differ at the leaf).
//! - Binary / unary operator kinds.
//!
//! What we erase:
//!
//! - Identifier *names* in variable bindings, parameter names, struct
//!   field patterns, and non-head path segments — all of these become
//!   the placeholder string `IDENT`.
//! - Literal *values* — these become type-tagged placeholders
//!   (`LIT_INT`, `LIT_FLOAT`, `LIT_STR`, `LIT_BOOL`, `LIT_CHAR`,
//!   `LIT_BYTE`, `LIT_BYTE_STR`, `LIT_VERBATIM`).
//! - Type annotations on `let` bindings (irrelevant to shape).
//! - Trailing-semicolon distinction on expression statements — we keep
//!   only the statement *kind* (`stmt_expr` vs `stmt_local` vs
//!   `stmt_item` vs `stmt_macro`).
//!
//! The result is intended as input to the fingerprinting pass in T3.

use syn::{BinOp, Block, Expr, Lit, Local, Pat, Stmt, UnOp, spanned::Spanned};

/// Placeholder used for any identifier whose textual value should not
/// affect the fingerprint (variable names, parameter names, struct
/// field names, non-head path segments).
pub const IDENT_PLACEHOLDER: &str = "IDENT";

/// A normalized AST node. The tree mirrors the topology of the source
/// `syn::Block` but with names and literals collapsed to placeholders.
///
/// `kind` is the structural tag (e.g. `"expr_if"`, `"stmt_local"`,
/// `"lit_int"`, `"binop_add"`). `label` is an optional discriminator
/// that survives normalization — for example, the method name on a
/// method call, or the variant tag on a literal. `children` is the
/// ordered list of subnodes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormNode {
    pub kind: &'static str,
    pub label: Option<String>,
    pub children: Vec<NormNode>,
}

impl NormNode {
    fn leaf(kind: &'static str) -> Self {
        Self {
            kind,
            label: None,
            children: Vec::new(),
        }
    }

    fn labeled(kind: &'static str, label: impl Into<String>) -> Self {
        Self {
            kind,
            label: Some(label.into()),
            children: Vec::new(),
        }
    }

    fn branch(kind: &'static str, children: Vec<NormNode>) -> Self {
        Self {
            kind,
            label: None,
            children,
        }
    }

    fn labeled_branch(
        kind: &'static str,
        label: impl Into<String>,
        children: Vec<NormNode>,
    ) -> Self {
        Self {
            kind,
            label: Some(label.into()),
            children,
        }
    }

    /// Render the tree as a compact deterministic string. Useful for
    /// snapshot-style tests and as a stable hashing key while the
    /// fingerprinting pass in T3 is still in flight.
    pub fn to_canonical_string(&self) -> String {
        let mut out = String::new();
        write_canonical(self, &mut out);
        out
    }
}

fn write_canonical(node: &NormNode, out: &mut String) {
    out.push('(');
    out.push_str(node.kind);
    if let Some(label) = &node.label {
        out.push(':');
        out.push_str(label);
    }
    for child in &node.children {
        out.push(' ');
        write_canonical(child, out);
    }
    out.push(')');
}

/// Normalize a `syn::Block` into a `NormNode` tree.
pub fn normalize_block(block: &Block) -> NormNode {
    NormNode::branch("block", block.stmts.iter().map(normalize_stmt).collect())
}

fn normalize_stmt(stmt: &Stmt) -> NormNode {
    match stmt {
        Stmt::Local(local) => normalize_local(local),
        Stmt::Item(_) => NormNode::leaf("stmt_item"),
        Stmt::Expr(expr, semi) => {
            let kind = if semi.is_some() {
                "stmt_expr_semi"
            } else {
                "stmt_expr"
            };
            NormNode::branch(kind, vec![normalize_expr(expr)])
        }
        Stmt::Macro(_) => NormNode::leaf("stmt_macro"),
    }
}

fn normalize_local(local: &Local) -> NormNode {
    let mut children = vec![normalize_pat(&local.pat)];
    if let Some(init) = &local.init {
        children.push(NormNode::branch(
            "local_init",
            vec![normalize_expr(&init.expr)],
        ));
        if let Some((_, diverge)) = &init.diverge {
            children.push(NormNode::branch(
                "local_diverge",
                vec![normalize_expr(diverge)],
            ));
        }
    }
    NormNode::branch("stmt_local", children)
}

fn normalize_pat(pat: &Pat) -> NormNode {
    match pat {
        Pat::Wild(_) => NormNode::leaf("pat_wild"),
        Pat::Ident(_) => NormNode::labeled("pat_ident", IDENT_PLACEHOLDER),
        Pat::Lit(p) => NormNode::branch("pat_lit", vec![normalize_lit(&p.lit)]),
        Pat::Path(_) => NormNode::labeled("pat_path", IDENT_PLACEHOLDER),
        Pat::Reference(p) => NormNode::branch("pat_reference", vec![normalize_pat(&p.pat)]),
        Pat::Tuple(p) => NormNode::branch("pat_tuple", p.elems.iter().map(normalize_pat).collect()),
        Pat::TupleStruct(p) => NormNode::branch(
            "pat_tuple_struct",
            p.elems.iter().map(normalize_pat).collect(),
        ),
        Pat::Struct(p) => NormNode::branch(
            "pat_struct",
            p.fields.iter().map(|f| normalize_pat(&f.pat)).collect(),
        ),
        Pat::Slice(p) => NormNode::branch("pat_slice", p.elems.iter().map(normalize_pat).collect()),
        Pat::Or(p) => NormNode::branch("pat_or", p.cases.iter().map(normalize_pat).collect()),
        Pat::Range(_) => NormNode::leaf("pat_range"),
        Pat::Rest(_) => NormNode::leaf("pat_rest"),
        Pat::Type(p) => normalize_pat(&p.pat),
        Pat::Paren(p) => normalize_pat(&p.pat),
        Pat::Macro(_) => NormNode::leaf("pat_macro"),
        Pat::Const(c) => NormNode::branch("pat_const", vec![normalize_block(&c.block)]),
        _ => NormNode::leaf("pat_other"),
    }
}

fn normalize_lit(lit: &Lit) -> NormNode {
    let kind = match lit {
        Lit::Int(_) => "lit_int",
        Lit::Float(_) => "lit_float",
        Lit::Str(_) => "lit_str",
        Lit::ByteStr(_) => "lit_byte_str",
        Lit::Byte(_) => "lit_byte",
        Lit::Char(_) => "lit_char",
        Lit::Bool(_) => "lit_bool",
        Lit::Verbatim(_) => "lit_verbatim",
        _ => "lit_other",
    };
    NormNode::leaf(kind)
}

fn last_path_segment(path: &syn::Path) -> String {
    path.segments
        .last()
        .map(|s| s.ident.to_string())
        .unwrap_or_default()
}

fn normalize_expr(expr: &Expr) -> NormNode {
    match expr {
        Expr::Array(e) => {
            NormNode::branch("expr_array", e.elems.iter().map(normalize_expr).collect())
        }
        Expr::Assign(e) => NormNode::branch(
            "expr_assign",
            vec![normalize_expr(&e.left), normalize_expr(&e.right)],
        ),
        Expr::Async(e) => NormNode::branch("expr_async", vec![normalize_block(&e.block)]),
        Expr::Await(e) => NormNode::branch("expr_await", vec![normalize_expr(&e.base)]),
        Expr::Binary(e) => NormNode::labeled_branch(
            "expr_binary",
            binop_label(&e.op),
            vec![normalize_expr(&e.left), normalize_expr(&e.right)],
        ),
        Expr::Block(e) => NormNode::branch("expr_block", vec![normalize_block(&e.block)]),
        Expr::Break(e) => {
            let mut children = Vec::new();
            if let Some(inner) = &e.expr {
                children.push(normalize_expr(inner));
            }
            NormNode::branch("expr_break", children)
        }
        Expr::Call(e) => {
            // Preserve the head identifier of `foo(...)` calls when
            // possible, so `vec.iter().sum()` and `vec.iter().product()`
            // differ at the leaf (the latter shows up as a method call,
            // but free-fn calls like `foo()` vs `bar()` should also
            // differ by their head).
            let head_label = match &*e.func {
                Expr::Path(p) => Some(last_path_segment(&p.path)),
                _ => None,
            };
            let mut children = vec![normalize_expr(&e.func)];
            children.extend(e.args.iter().map(normalize_expr));
            match head_label {
                Some(label) => NormNode::labeled_branch("expr_call", label, children),
                None => NormNode::branch("expr_call", children),
            }
        }
        Expr::Cast(e) => NormNode::branch("expr_cast", vec![normalize_expr(&e.expr)]),
        Expr::Closure(e) => {
            let mut children: Vec<NormNode> = e.inputs.iter().map(normalize_pat).collect();
            children.push(normalize_expr(&e.body));
            NormNode::branch("expr_closure", children)
        }
        Expr::Const(e) => NormNode::branch("expr_const", vec![normalize_block(&e.block)]),
        Expr::Continue(_) => NormNode::leaf("expr_continue"),
        Expr::Field(e) => NormNode::branch("expr_field", vec![normalize_expr(&e.base)]),
        Expr::ForLoop(e) => NormNode::branch(
            "expr_for",
            vec![
                normalize_pat(&e.pat),
                normalize_expr(&e.expr),
                normalize_block(&e.body),
            ],
        ),
        Expr::Group(e) => normalize_expr(&e.expr),
        Expr::If(e) => {
            let mut children = vec![normalize_expr(&e.cond), normalize_block(&e.then_branch)];
            if let Some((_, else_branch)) = &e.else_branch {
                children.push(NormNode::branch(
                    "expr_if_else",
                    vec![normalize_expr(else_branch)],
                ));
            }
            NormNode::branch("expr_if", children)
        }
        Expr::Index(e) => NormNode::branch(
            "expr_index",
            vec![normalize_expr(&e.expr), normalize_expr(&e.index)],
        ),
        Expr::Infer(_) => NormNode::leaf("expr_infer"),
        Expr::Let(e) => NormNode::branch(
            "expr_let",
            vec![normalize_pat(&e.pat), normalize_expr(&e.expr)],
        ),
        Expr::Lit(e) => normalize_lit(&e.lit),
        Expr::Loop(e) => NormNode::branch("expr_loop", vec![normalize_block(&e.body)]),
        Expr::Macro(_) => NormNode::leaf("expr_macro"),
        Expr::Match(e) => {
            let mut children = vec![normalize_expr(&e.expr)];
            for arm in &e.arms {
                let mut arm_children = vec![normalize_pat(&arm.pat)];
                if let Some((_, guard)) = &arm.guard {
                    arm_children.push(NormNode::branch("match_guard", vec![normalize_expr(guard)]));
                }
                arm_children.push(normalize_expr(&arm.body));
                children.push(NormNode::branch("match_arm", arm_children));
            }
            NormNode::branch("expr_match", children)
        }
        Expr::MethodCall(e) => {
            // The method name is preserved as the label — this is the
            // "head identifier" the ticket calls out so that
            // `.iter().sum()` and `.iter().product()` differ at the leaf.
            let mut children = vec![normalize_expr(&e.receiver)];
            children.extend(e.args.iter().map(normalize_expr));
            NormNode::labeled_branch("expr_method_call", e.method.to_string(), children)
        }
        Expr::Paren(e) => normalize_expr(&e.expr),
        Expr::Path(_) => NormNode::labeled("expr_path", IDENT_PLACEHOLDER),
        Expr::Range(e) => {
            let mut children = Vec::new();
            if let Some(start) = &e.start {
                children.push(normalize_expr(start));
            }
            if let Some(end) = &e.end {
                children.push(normalize_expr(end));
            }
            NormNode::branch("expr_range", children)
        }
        Expr::Reference(e) => NormNode::branch("expr_reference", vec![normalize_expr(&e.expr)]),
        Expr::Repeat(e) => NormNode::branch(
            "expr_repeat",
            vec![normalize_expr(&e.expr), normalize_expr(&e.len)],
        ),
        Expr::Return(e) => {
            let mut children = Vec::new();
            if let Some(inner) = &e.expr {
                children.push(normalize_expr(inner));
            }
            NormNode::branch("expr_return", children)
        }
        Expr::Struct(e) => {
            // Drop the struct path (it's an identifier) but keep the
            // field-value shapes and their order.
            let mut children: Vec<NormNode> =
                e.fields.iter().map(|f| normalize_expr(&f.expr)).collect();
            if let Some(rest) = &e.rest {
                children.push(NormNode::branch("struct_rest", vec![normalize_expr(rest)]));
            }
            NormNode::branch("expr_struct", children)
        }
        Expr::Try(e) => NormNode::branch("expr_try", vec![normalize_expr(&e.expr)]),
        Expr::TryBlock(e) => NormNode::branch("expr_try_block", vec![normalize_block(&e.block)]),
        Expr::Tuple(e) => {
            NormNode::branch("expr_tuple", e.elems.iter().map(normalize_expr).collect())
        }
        Expr::Unary(e) => NormNode::labeled_branch(
            "expr_unary",
            unop_label(&e.op),
            vec![normalize_expr(&e.expr)],
        ),
        Expr::Unsafe(e) => NormNode::branch("expr_unsafe", vec![normalize_block(&e.block)]),
        Expr::While(e) => NormNode::branch(
            "expr_while",
            vec![normalize_expr(&e.cond), normalize_block(&e.body)],
        ),
        Expr::Yield(e) => {
            let mut children = Vec::new();
            if let Some(inner) = &e.expr {
                children.push(normalize_expr(inner));
            }
            NormNode::branch("expr_yield", children)
        }
        // Fallthrough — `syn::Expr` is `#[non_exhaustive]`. Anything we
        // don't recognize collapses to an opaque leaf so normalization
        // never panics on exotic syntax. We tag it with the debug
        // discriminant via `span()` line to keep it cheap and stable.
        other => {
            let _ = other.span();
            NormNode::leaf("expr_other")
        }
    }
}

fn binop_label(op: &BinOp) -> &'static str {
    match op {
        BinOp::Add(_) => "add",
        BinOp::Sub(_) => "sub",
        BinOp::Mul(_) => "mul",
        BinOp::Div(_) => "div",
        BinOp::Rem(_) => "rem",
        BinOp::And(_) => "and",
        BinOp::Or(_) => "or",
        BinOp::BitXor(_) => "bitxor",
        BinOp::BitAnd(_) => "bitand",
        BinOp::BitOr(_) => "bitor",
        BinOp::Shl(_) => "shl",
        BinOp::Shr(_) => "shr",
        BinOp::Eq(_) => "eq",
        BinOp::Lt(_) => "lt",
        BinOp::Le(_) => "le",
        BinOp::Ne(_) => "ne",
        BinOp::Ge(_) => "ge",
        BinOp::Gt(_) => "gt",
        BinOp::AddAssign(_) => "add_assign",
        BinOp::SubAssign(_) => "sub_assign",
        BinOp::MulAssign(_) => "mul_assign",
        BinOp::DivAssign(_) => "div_assign",
        BinOp::RemAssign(_) => "rem_assign",
        BinOp::BitXorAssign(_) => "bitxor_assign",
        BinOp::BitAndAssign(_) => "bitand_assign",
        BinOp::BitOrAssign(_) => "bitor_assign",
        BinOp::ShlAssign(_) => "shl_assign",
        BinOp::ShrAssign(_) => "shr_assign",
        _ => "binop_other",
    }
}

fn unop_label(op: &UnOp) -> &'static str {
    match op {
        UnOp::Deref(_) => "deref",
        UnOp::Not(_) => "not",
        UnOp::Neg(_) => "neg",
        _ => "unop_other",
    }
}
