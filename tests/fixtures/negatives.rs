// Negative cases: four structurally unrelated functions that should
// never cluster with each other and should never cross the default
// similarity threshold. Each is large enough (>= min_lines = 4,
// >= min_nodes ~= 20) to be a legitimate candidate — the point is
// that legitimacy alone must not produce false positives.

pub enum Tree {
    Leaf(i32),
    Node(Box<Tree>, Box<Tree>),
}

pub fn tree_sum(t: &Tree) -> i32 {
    match t {
        Tree::Leaf(v) => *v,
        Tree::Node(l, r) => tree_sum(l) + tree_sum(r),
    }
}

pub fn format_pair(label: &str, value: i64) -> String {
    let mut out = String::new();
    out.push_str(label);
    out.push_str(" = ");
    out.push_str(&value.to_string());
    out.push('.');
    out
}

pub fn config_root() -> &'static str {
    let fallback = "/etc/cargo-dry";
    match option_env!("CARGO_DRY_ROOT") {
        Some(s) => s,
        None => fallback,
    }
}

pub enum Light {
    Red,
    Yellow,
    Green,
}

pub fn advance(light: Light) -> Light {
    match light {
        Light::Red => Light::Green,
        Light::Green => Light::Yellow,
        Light::Yellow => Light::Red,
    }
}
