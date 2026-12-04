#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Report Rust item and method boundaries using syn, without changing source files."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = """[package]
name = "synthesis-architecture-audit"
version = "0.0.0"
edition = "2024"
[workspace]
[dependencies]
syn = { version = "=2.0.119", features = ["full", "extra-traits"] }
proc-macro2 = { version = "=1.0.107", features = ["span-locations"] }
"""
SOURCE = r"""
use syn::{spanned::Spanned, Item, ImplItem, Visibility};
use proc_macro2::Span;
fn record(kind: &str, name: &str, span: Span, extra: &str) {
    println!("{}\t{}\t{}\t{}\t{}\t{}\t{}", kind, name,
        span.start().line, span.start().column, span.end().line,
        span.end().column, extra);
}
fn visibility(vis: &Visibility) -> &'static str {
    match vis { Visibility::Inherited => "private", _ => "visible" }
}
fn main() {
    for path in std::env::args().skip(1) {
        let source = std::fs::read_to_string(&path).unwrap();
        let file = syn::parse_file(&source).unwrap();
        println!("FILE\t{}\t{}\t{}", path, source.lines().count(), source.len());
        for item in &file.items {
            let span = item.span();
            match item {
                Item::Fn(x) => record("fn", &x.sig.ident.to_string(), span, visibility(&x.vis)),
                Item::Struct(x) => {
                    record("struct", &x.ident.to_string(), span, visibility(&x.vis));
                    for f in &x.fields {
                        if let Some(name) = &f.ident {
                            record("field", &name.to_string(), f.span(), visibility(&f.vis));
                        }
                    }
                }
                Item::Enum(x) => record("enum", &x.ident.to_string(), span, visibility(&x.vis)),
                Item::Impl(x) => {
                    let name = match x.self_ty.as_ref() {
                        syn::Type::Path(p) => p.path.segments.last().unwrap().ident.to_string(),
                        _ => "?".into(),
                    };
                    let trait_name = x.trait_.as_ref().map(|(_, p, _)| p.segments.last().unwrap().ident.to_string()).unwrap_or_default();
                    record("impl", &name, span, &trait_name);
                    for i in &x.items {
                        if let ImplItem::Fn(f) = i {
                            record("method", &f.sig.ident.to_string(), f.span(), &name);
                        }
                    }
                }
                Item::Mod(x) => record("mod", &x.ident.to_string(), span, ""),
                Item::Use(_) => record("use", "", span, ""),
                Item::Const(x) => record("const", &x.ident.to_string(), span, visibility(&x.vis)),
                Item::Static(x) => record("static", &x.ident.to_string(), span, visibility(&x.vis)),
                Item::Type(x) => record("type", &x.ident.to_string(), span, visibility(&x.vis)),
                _ => record("other", "", span, ""),
            }
        }
    }
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="+", type=Path)
    parser.add_argument("--target-dir", type=Path, default=ROOT / "build" / "architecture-audit")
    args = parser.parse_args()
    args.target_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="synthesis-ast-") as directory:
        project = Path(directory)
        (project / "src").mkdir()
        (project / "Cargo.toml").write_text(MANIFEST, encoding="utf-8")
        (project / "src" / "main.rs").write_text(SOURCE, encoding="utf-8")
        env = dict(os.environ, CARGO_BUILD_JOBS="2", CARGO_TARGET_DIR=str(args.target_dir.resolve()))
        subprocess.run(["cargo", "run", "--offline", "--quiet", "--manifest-path",
                        str(project / "Cargo.toml"), "--",
                        *(str(path.resolve()) for path in args.paths)], check=True, env=env)


if __name__ == "__main__":
    main()
