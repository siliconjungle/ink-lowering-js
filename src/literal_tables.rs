//! Private literal rows, shared only by direct, nonescaping indexed reads.
use ink_core::collection_facts::tables::{LiteralTables, Selection, Table};
use std::fmt::Write;

fn decision(tree: &Selection<'_>, out: &mut String) {
    match tree {
        Selection::Row(index) => write!(out, "__inkRow{index}()").unwrap(),
        Selection::If {
            operator,
            threshold,
            yes,
            no,
        } => {
            let op = match *operator {
                "==" => "===",
                "!=" => "!==",
                op => op,
            };
            write!(out, "(key{op}{threshold}?").unwrap();
            decision(yes, out);
            out.push(':');
            decision(no, out);
            out.push(')');
        }
    }
}

pub(super) fn emit(tables: &LiteralTables<'_>, out: &mut String) {
    for (index, table) in tables.definitions() {
        match table {
            // Each slot is private to the module. Use the existing literal
            // emitter, including its float carriers, on the first read only.
            // Other calls to __fn still return freshly allocated arrays.
            Table::Literal => writeln!(out,
                "let __inkData{index};function __inkRow{index}(){{return __inkData{index}??=__fn{index}();}}"
            ).unwrap(),
            Table::Select(tree) => {
                write!(out,"function __inkRow{index}(key){{return ").unwrap();
                decision(tree,out);
                out.push_str(";}\n");
            }
        }
    }
}
