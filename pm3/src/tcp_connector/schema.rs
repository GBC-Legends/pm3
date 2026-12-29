//! `pm3 schema` and `pm3 explain PATH`: what the files take, without the
//! daemon and without the network.

use crate::tcp_connector::Result;
use crate::ui;
use pm3_common::protocol::ErrorReport;
use pm3_common::schema::{self, Node};

/// `string · default 5s · may repeat · since 0.8.0`.
fn facts(n: &Node) -> String {
    let mut out = Vec::new();
    if !n.value.is_empty() {
        out.push(n.value.to_string());
    } else {
        out.push("block".into());
    }
    if let Some(d) = n.default {
        out.push(format!("default {d}"));
    }
    if n.repeat {
        out.push("may repeat".into());
    }
    if !n.since.is_empty() {
        out.push(format!("since {}", n.since));
    }
    out.join(" · ")
}

fn tree(nodes: &[Node], depth: usize, out: &mut String) {
    for n in nodes {
        let pad = "  ".repeat(depth);
        out.push_str(&format!(
            "{pad}{}  {}\n{pad}  {}\n",
            ui::bold(n.name),
            ui::dim(facts(n)),
            n.doc
        ));
        tree(n.children, depth + 1, out);
    }
}

pub fn print() -> Result<()> {
    if ui::json() {
        println!("{}", schema::json());
        return Ok(());
    }
    let mut out = String::new();
    for (file, nodes) in [
        ("infra.pm3.kdl", schema::INFRA),
        ("~/.pm3/pm3.kdl", schema::DAEMON),
    ] {
        out.push_str(&format!("{}\n", ui::bold(file)));
        tree(nodes, 1, &mut out);
        out.push('\n');
    }
    out.push_str(&ui::dim(
        "one node in full: pm3 explain database.backup.to · for tools: pm3 schema --json\n",
    ));
    print!("{out}");
    Ok(())
}

pub fn explain(path: &str) -> Result<()> {
    let n = schema::find(path).map_err(|e| {
        ErrorReport::new(format!("pm3 explain {path}"))
            .detail("because", e)
            .hint("the whole list: pm3 schema")
    })?;
    if ui::json() {
        println!("{}", serde_json::to_value(n).unwrap_or_default());
        return Ok(());
    }
    println!("{}  {}", ui::bold(path), ui::dim(facts(n)));
    println!("  {}", n.doc);
    if !n.values.is_empty() {
        println!("  {} {}", ui::dim("values:"), n.values.join(", "));
    }
    if !n.props.is_empty() {
        let p: Vec<String> = n.props.iter().map(|p| format!("{p}=")).collect();
        println!("  {} {}", ui::dim("properties:"), p.join(" "));
    }
    if !n.children.is_empty() {
        println!("  {}", ui::dim("takes:"));
        let w = n.children.iter().map(|c| c.name.len()).max().unwrap_or(0);
        for c in n.children {
            println!("    {:w$}  {}", c.name, c.doc);
        }
    }
    if let Some(e) = n.example {
        println!("  {}", ui::dim("example:"));
        for line in e.lines() {
            println!("    {line}");
        }
    }
    Ok(())
}
