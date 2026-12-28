//! tree-sitter 语义分析补充：判定内联脚本是否含无界输出信号。
//!
//! 与 ~/.freehand/context-mode/ts_guard.py 等价：仅在 route 的 python/正则判定
//! 给出 None 时作为补充信号调用；语言按调用者显式前置判断；解析失败返回 None。

use tree_sitter::{Node, Parser};

fn walk_preorder<'a>(root: Node<'a>) -> Vec<Node<'a>> {
    let mut out: Vec<Node<'a>> = Vec::new();
    let mut stack: Vec<Node<'a>> = vec![root];
    while let Some(n) = stack.pop() {
        out.push(n);
        let mut cursor = n.walk();
        let children: Vec<Node> = n.children(&mut cursor).collect();
        for c in children.into_iter().rev() {
            stack.push(c);
        }
    }
    out
}

fn node_text<'a>(node: Node, src: &'a [u8]) -> &'a str {
    std::str::from_utf8(&src[node.start_byte()..node.end_byte()]).unwrap_or("")
}

fn python_signals(root: Node, src: &[u8]) -> Option<String> {
    for n in walk_preorder(root) {
        if n.kind() != "call" {
            continue;
        }
        let text = node_text(n, src);
        if ["os.listdir", "os.walk", "glob.glob(", "scandir("]
            .iter()
            .any(|x| text.contains(x))
        {
            return Some("目录遍历".to_string());
        }
        if ["subprocess.", "os.system(", "os.popen("]
            .iter()
            .any(|x| text.contains(x))
        {
            return Some("子进程输出".to_string());
        }
        if [".read()", ".readlines()", "read_text()"]
            .iter()
            .any(|x| text.contains(x))
        {
            return Some("文件读取".to_string());
        }
    }
    None
}

fn js_signals(root: Node, src: &[u8]) -> Option<String> {
    for n in walk_preorder(root) {
        if n.kind() != "call_expression" {
            continue;
        }
        let text = node_text(n, src);
        if ["readdir", "readdirSync", "glob("]
            .iter()
            .any(|x| text.contains(x))
        {
            return Some("目录遍历".to_string());
        }
        if ["exec(", "execSync(", "spawn(", "spawnSync("]
            .iter()
            .any(|x| text.contains(x))
        {
            return Some("子进程输出".to_string());
        }
        if ["fetch(", "http.get(", "https.get(", "axios."]
            .iter()
            .any(|x| text.contains(x))
        {
            return Some("网络响应体".to_string());
        }
        if ["readFileSync", ".readFile(", "fs.readFile"]
            .iter()
            .any(|x| text.contains(x))
        {
            return Some("文件读取".to_string());
        }
    }
    None
}

fn bash_signals(root: Node, src: &[u8]) -> Option<String> {
    for n in walk_preorder(root) {
        if n.kind() != "command" {
            continue;
        }
        let text = node_text(n, src).trim();
        let head = text.split_whitespace().next().unwrap_or("");
        let in_pipeline = n.parent().map(|p| p.kind() == "pipeline").unwrap_or(false);
        // find/curl 即使接管道输出仍可能很大，保留判定
        if head == "find" || head == "tree" {
            return Some("目录遍历".to_string());
        }
        if head == "curl" || head == "wget" {
            return Some("网络响应体".to_string());
        }
        if (head == "cat" || head == "nl" || head == "tac") && !in_pipeline && !text.contains('>') {
            return Some("文件全文输出".to_string());
        }
    }
    None
}

pub fn analyze(body: &str, language: &str) -> Option<String> {
    let lang = match language {
        "python" => tree_sitter_python::LANGUAGE.into(),
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "bash" => tree_sitter_bash::LANGUAGE.into(),
        _ => return None,
    };
    let mut parser = Parser::new();
    parser.set_language(&lang).ok()?;
    let tree = parser.parse(body, None)?;
    let root = tree.root_node();
    let src = body.as_bytes();
    match language {
        "python" => python_signals(root, src),
        "javascript" => js_signals(root, src),
        "bash" => bash_signals(root, src),
        _ => None,
    }
}
