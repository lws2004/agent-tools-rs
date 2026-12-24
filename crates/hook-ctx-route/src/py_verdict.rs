//! Python 内联/heredoc 脚本判定（等价 ~/.freehand/context-mode/route.py 的 _py_script_verdict）。
//!
//! 用 tree-sitter-python 遍历 AST：收集字符串常量赋值、open/Path 读取调用、读出变量，
//! 检查 print/stdout 是否把读出变量无界打印、for/comprehension 是否迭代读出变量。
//! 返回 (handled, risk)：handled=false 表示语法/语义超出判定能力，交回旧正则逻辑。

use at_core::pathutil;
use std::collections::{HashMap, HashSet, VecDeque};
use tree_sitter::{Node, Parser};

const BOUND_MAX: i64 = 20000;

fn node_text<'a>(node: Node, src: &'a str) -> &'a str {
    &src[node.start_byte()..node.end_byte()]
}

fn walk_bfs<'a>(root: Node<'a>) -> Vec<Node<'a>> {
    let mut out: Vec<Node<'a>> = Vec::new();
    let mut q: VecDeque<Node<'a>> = VecDeque::new();
    q.push_back(root);
    while let Some(n) = q.pop_front() {
        out.push(n);
        let mut cursor = n.walk();
        for c in n.children(&mut cursor) {
            q.push_back(c);
        }
    }
    out
}

fn walk_subtree<'a>(root: Node<'a>) -> Vec<Node<'a>> {
    let mut out: Vec<Node<'a>> = Vec::new();
    let mut q: VecDeque<Node<'a>> = VecDeque::new();
    q.push_back(root);
    while let Some(n) = q.pop_front() {
        out.push(n);
        let mut cursor = n.walk();
        for c in n.children(&mut cursor) {
            q.push_back(c);
        }
    }
    out
}

/// 字符串常量节点取内容；含插值（f-string）不算常量。
fn string_value(node: Node, src: &str) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let mut cursor = node.walk();
    let mut has_interp = false;
    let mut content = String::new();
    for c in node.children(&mut cursor) {
        match c.kind() {
            "interpolation" => has_interp = true,
            "string_content" => content.push_str(node_text(c, src)),
            _ => {}
        }
    }
    if has_interp {
        return None;
    }
    Some(content)
}

/// 等价 `_py_dotted`：属性链 + Name/Call 末端拼点分名；其它形态返回 None。
fn dotted(node: Node, src: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = node;
    loop {
        match cur.kind() {
            "attribute" => {
                let attr = cur.child_by_field_name("attribute")?;
                parts.push(node_text(attr, src).to_string());
                cur = cur.child_by_field_name("object")?;
            }
            "identifier" => {
                parts.push(node_text(cur, src).to_string());
                parts.reverse();
                return Some(parts.join("."));
            }
            "call" => {
                cur = cur.child_by_field_name("function")?;
            }
            _ => return None,
        }
    }
}

fn call_args<'a>(call: Node<'a>) -> Vec<Node<'a>> {
    let mut out: Vec<Node<'a>> = Vec::new();
    if let Some(args) = call.child_by_field_name("arguments") {
        let mut cursor = args.walk();
        for c in args.named_children(&mut cursor) {
            match c.kind() {
                "keyword_argument" | "list_splat" | "dictionary_splat" => {}
                _ => out.push(c),
            }
        }
    }
    out
}

fn call_keywords<'a>(call: Node<'a>, src: &str) -> Vec<(String, Node<'a>)> {
    let mut out: Vec<(String, Node<'a>)> = Vec::new();
    if let Some(args) = call.child_by_field_name("arguments") {
        let mut cursor = args.walk();
        for c in args.named_children(&mut cursor) {
            if c.kind() == "keyword_argument" {
                if let (Some(name), Some(value)) = (
                    c.child_by_field_name("name"),
                    c.child_by_field_name("value"),
                ) {
                    out.push((node_text(name, src).to_string(), value));
                }
            }
        }
    }
    out
}

/// 单 target 名字赋值（排除链式 `a = b = 1` 与带注解赋值）。
fn assign_single_name<'a>(node: Node<'a>, src: &str) -> Option<(String, Node<'a>)> {
    if node.kind() != "assignment" {
        return None;
    }
    if node.child_by_field_name("type").is_some() {
        return None;
    }
    let left = node.child_by_field_name("left")?;
    let right = node.child_by_field_name("right")?;
    if left.kind() != "identifier" {
        return None;
    }
    if right.kind() == "assignment" {
        return None;
    }
    Some((node_text(left, src).to_string(), right))
}

fn int_value(node: Node, src: &str) -> Option<i64> {
    if node.kind() != "integer" {
        return None;
    }
    let text = node_text(node, src).replace('_', "");
    let t = text.as_str();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).ok();
    }
    if let Some(o) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
        return i64::from_str_radix(o, 8).ok();
    }
    if let Some(b) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        return i64::from_str_radix(b, 2).ok();
    }
    t.parse::<i64>().ok()
}

/// tree-sitter-python 的 slice 节点没有命名字段：children 是
/// `[lower] ':' [upper] [':' [step]]`。按冒号分段取 upper（第二个冒号前）。
fn slice_upper<'a>(sl: Node<'a>) -> Option<Node<'a>> {
    let mut colons = 0usize;
    let mut cursor = sl.walk();
    for child in sl.children(&mut cursor) {
        if child.kind() == ":" {
            colons += 1;
            continue;
        }
        if colons == 1 {
            return Some(child);
        }
        if colons >= 2 {
            break;
        }
    }
    None
}

fn bounded_slice(node: Node, src: &str) -> bool {
    if node.kind() != "subscript" {
        return false;
    }
    let sl = match node.child_by_field_name("subscript") {
        Some(s) => s,
        None => return false,
    };
    if sl.kind() != "slice" {
        return false;
    }
    // Python ast: slice.upper 对应 tree-sitter slice 第一个冒号后的表达式
    let stop = match slice_upper(sl) {
        Some(s) => s,
        None => return false,
    };
    match int_value(stop, src) {
        Some(v) => v <= BOUND_MAX,
        None => false,
    }
}

fn write_mode(inner_call: Node, src: &str) -> bool {
    let args = call_args(inner_call);
    let mut mode: Option<String> = None;
    if args.len() >= 2 {
        if let Some(s) = string_value(args[1], src) {
            mode = Some(s);
        }
    }
    for (name, val) in call_keywords(inner_call, src) {
        if name == "mode" {
            if let Some(s) = string_value(val, src) {
                mode = Some(s);
            }
        }
    }
    match mode {
        Some(m) => m.chars().any(|ch| "wax+".contains(ch)),
        None => false,
    }
}

fn is_read_call<'a>(node: Node<'a>, src: &str) -> Option<Node<'a>> {
    if node.kind() != "call" {
        return None;
    }
    let func = node.child_by_field_name("function")?;
    if func.kind() != "attribute" {
        return None;
    }
    let attr = func.child_by_field_name("attribute")?;
    let attr_name = node_text(attr, src);
    if !matches!(attr_name, "read" | "read_text" | "read_bytes" | "readlines") {
        return None;
    }
    let inner = func.child_by_field_name("object")?;
    if inner.kind() != "call" {
        return None;
    }
    let iname = inner
        .child_by_field_name("function")
        .and_then(|f| dotted(f, src))
        .unwrap_or_default();
    if iname == "open"
        || iname == "builtins.open"
        || iname == "io.open"
        || iname == "Path"
        || iname.ends_with(".Path")
    {
        Some(inner)
    } else {
        None
    }
}

struct VerdictCtx<'a> {
    src: &'a str,
    read_vars: HashSet<String>,
    read_ids: HashSet<(usize, usize)>,
}

fn unsafe_arg(node: Node, ctx: &VerdictCtx) -> bool {
    if node.kind() == "identifier" {
        return ctx.read_vars.contains(node_text(node, ctx.src));
    }
    if node.kind() == "call" && ctx.read_ids.contains(&(node.start_byte(), node.end_byte())) {
        return true;
    }
    if bounded_slice(node, ctx.src) {
        if let Some(sl) = node.child_by_field_name("subscript") {
            return unsafe_arg(sl, ctx);
        }
        return false;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if unsafe_arg(child, ctx) {
            return true;
        }
    }
    false
}

/// 等价 Python ast.parse 的模块级前导缩进检查（IndentationError）。
fn has_module_indent(body: &str) -> bool {
    for line in body.lines() {
        if line.trim().is_empty() {
            continue;
        }
        return line.starts_with(' ') || line.starts_with('\t');
    }
    false
}

fn py_danger(dotted_name: &str) -> bool {
    let names = [
        "os.walk",
        "os.listdir",
        "os.scandir",
        "os.system",
        "os.popen",
        "os.remove",
        "os.unlink",
        "os.rmdir",
    ];
    if names.contains(&dotted_name) {
        return true;
    }
    [
        "shutil.",
        "glob.",
        "subprocess.",
        "socket.",
        "requests.",
        "urllib.",
        "http.",
    ]
    .iter()
    .any(|p| dotted_name.starts_with(p))
}

pub fn py_script_verdict(body: &str, cwd: Option<&str>) -> (bool, Option<String>) {
    if has_module_indent(body) {
        return (false, None);
    }
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .is_err()
    {
        return (false, None);
    }
    let tree = match parser.parse(body, None) {
        Some(t) => t,
        None => return (false, None),
    };
    let root = tree.root_node();
    if root.has_error() {
        return (false, None);
    }
    let src = body;
    let nodes = walk_bfs(root);

    let mut const_str: HashMap<String, String> = HashMap::new();
    for node in &nodes {
        if let Some((name, right)) = assign_single_name(*node, src) {
            if let Some(v) = string_value(right, src) {
                const_str.insert(name, v);
            }
        }
    }

    let mut read_calls: Vec<Node> = Vec::new();
    for node in &nodes {
        if node.kind() != "call" {
            continue;
        }
        let func = match node.child_by_field_name("function") {
            Some(f) => f,
            None => continue,
        };
        if let Some(dn) = dotted(func, src) {
            if py_danger(&dn) {
                return (false, None);
            }
        }
        if let Some(inner) = is_read_call(*node, src) {
            if write_mode(inner, src) {
                continue;
            }
            read_calls.push(inner);
        }
    }

    let read_ids: HashSet<(usize, usize)> = read_calls
        .iter()
        .map(|c| (c.start_byte(), c.end_byte()))
        .collect();

    let mut read_vars: HashSet<String> = HashSet::new();
    for node in &nodes {
        if let Some((name, right)) = assign_single_name(*node, src) {
            if walk_subtree(right)
                .iter()
                .any(|c| c.kind() == "call" && read_ids.contains(&(c.start_byte(), c.end_byte())))
            {
                read_vars.insert(name);
            }
        }
    }

    let ctx = VerdictCtx {
        src,
        read_vars,
        read_ids,
    };

    for node in &nodes {
        if node.kind() == "call" {
            let func = node.child_by_field_name("function");
            let dotted_name = func.and_then(|f| dotted(f, src)).unwrap_or_default();
            let is_print = func
                .map(|f| f.kind() == "identifier" && node_text(f, src) == "print")
                .unwrap_or(false);
            if is_print || dotted_name == "sys.stdout.write" || dotted_name == "sys.stderr.write" {
                for a in call_args(*node) {
                    if unsafe_arg(a, &ctx) {
                        return (true, Some("文件读取".to_string()));
                    }
                }
                for (_, val) in call_keywords(*node, src) {
                    if unsafe_arg(val, &ctx) {
                        return (true, Some("文件读取".to_string()));
                    }
                }
            }
        }
        if node.kind() == "for_statement" || node.kind() == "for_in_clause" {
            let mut fcur = node.walk();
            let rights: Vec<Node> = node.children_by_field_name("right", &mut fcur).collect();
            for it in rights {
                if unsafe_arg(it, &ctx) {
                    return (false, None);
                }
            }
        }
    }

    for call in &read_calls {
        let args = call_args(*call);
        if args.is_empty() {
            return (false, None);
        }
        let arg0 = args[0];
        let raw = if let Some(s) = string_value(arg0, src) {
            s
        } else if arg0.kind() == "identifier" && const_str.contains_key(node_text(arg0, src)) {
            const_str[node_text(arg0, src)].clone()
        } else {
            return (false, None);
        };
        let mut path = pathutil::expanduser(&raw);
        if !pathutil::isabs(&path) {
            let base = match cwd {
                Some(c) => c.to_string(),
                None => std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| ".".to_string()),
            };
            path = pathutil::join(&base, &path);
        }
        if !std::path::Path::new(&path).is_file() {
            continue;
        }
    }
    (true, None)
}
