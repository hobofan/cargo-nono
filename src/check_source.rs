use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

#[cfg(feature = "proc_macro_spans")]
use std::io::BufRead;
use std::str::FromStr;
use syn::Expr;
use syn::Lit;
use syn::Meta;
use syn::MetaNameValue;
use syn::Token;
use syn::parse::Parse;
use syn::parse::ParseStream;
use syn::punctuated::Punctuated;
#[cfg(feature = "proc_macro_spans")]
use syn::spanned::Spanned;

use crate::check::*;

#[derive(Debug, PartialEq, Eq)]
pub enum SourceOffense {
    /// Source code is missing a `#![no_std]` attribute.
    /// Only valid for entry point file (main.rs / lib.rs).
    MissingNoStdAttribute,
    /// Source code contains an explicit `use std::` statement.
    UseStdStatement(UseStdStmt),
}

#[derive(Debug)]
pub struct UseStdStmt {
    src_path: PathBuf,
    #[cfg(feature = "proc_macro_spans")]
    item_tree: syn::UseTree,
}

impl UseStdStmt {
    #[cfg(feature = "proc_macro_spans")]
    // TODO: can be made available without proc_macro_spans by parsing from UseTree
    fn statement_str(&self) -> String {
        let file = File::open(&self.src_path).unwrap();
        let file = std::io::BufReader::new(file);
        let line = file
            .lines()
            .skip(self.item_tree.span().start().line - 1)
            .next()
            .unwrap()
            .unwrap();

        let raw_part: String = line
            .chars()
            .skip(self.item_tree.span().start().column)
            .take(self.item_tree.span().end().column - self.item_tree.span().start().column)
            .collect();

        raw_part
    }

    /// `std::path::PathBuf` -> `["std", "path", "PathBuf"]`
    #[cfg(feature = "proc_macro_spans")]
    fn path_parts(&self) -> Vec<String> {
        let raw_part = self.statement_str();
        raw_part.split("::").map(|n| n.to_owned()).collect()
    }
}

impl PartialEq for UseStdStmt {
    fn eq(&self, other: &UseStdStmt) -> bool {
        self.src_path == other.src_path
    }
}
impl Eq for UseStdStmt {}

#[cfg(feature = "proc_macro_spans")]
impl fmt::Display for UseStdStmt {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let file = File::open(&self.src_path).unwrap();
        let file = std::io::BufReader::new(file);
        let line = file
            .lines()
            .skip(self.item_tree.span().start().line - 1)
            .next()
            .unwrap()
            .unwrap();

        let statement_str = self.statement_str();

        let replacement_suggestion = find_use_std_statement_replacement(&self.path_parts());
        let replacement_suggestion = replacement_suggestion.map(|n| n.join("::"));

        writeln!(
            f,
            "   --> {src}:{line}:{column}",
            src = self
                .src_path
                .strip_prefix(std::env::current_dir().unwrap())
                .unwrap_or(&self.src_path)
                .display(),
            line = self.item_tree.span().start().line,
            column = self.item_tree.span().start().column
        )?;
        writeln!(f, "    |")?;

        writeln!(
            f,
            "{line_num:<4}|{line}",
            line_num = self.item_tree.span().start().line,
            line = line
        )?;

        let mut underline: Vec<char> = vec![];
        for _ in 0..self.item_tree.span().start().column {
            underline.push(' ');
        }
        for _ in self.item_tree.span().start().column..self.item_tree.span().end().column {
            underline.push('^');
        }
        let underline: String = underline.into_iter().collect();

        writeln!(f, "    |{line}", line = underline)?;
        if let Some(replacement_suggestion) = replacement_suggestion {
            writeln!(
                f,
                "help: Try replacing `{original}` with `{replacement}`.",
                original = statement_str,
                replacement = replacement_suggestion
            )?;
        }
        Ok(())
    }
}

#[cfg(not(feature = "proc_macro_spans"))]
impl fmt::Display for UseStdStmt {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        writeln!(
            f,
            "   --> {src}",
            src = self
                .src_path
                .strip_prefix(std::env::current_dir().unwrap())
                .unwrap_or(&self.src_path)
                .display(),
        )
    }
}

pub fn get_crate_support_from_source(main_src_path: &PathBuf) -> CrateSupport {
    let main_file_support = check_source(main_src_path, true);

    let mut offenses = vec![];
    match main_file_support {
        CrateSupport::OnlyWithoutFeature(_) => return main_file_support,
        CrateSupport::ProcMacro => return main_file_support,
        CrateSupport::SourceOffenses(mut off) => offenses.append(&mut off),
        CrateSupport::NoOffenseDetected => {}
    };

    let other_source_files_pattern = format!(
        "{}/**/*.rs",
        main_src_path.parent().unwrap().to_str().unwrap(),
    );
    let other_source_files = glob::glob(&other_source_files_pattern).unwrap();

    for other_source_file in other_source_files {
        let file_support = check_source(&other_source_file.unwrap(), false);
        if let CrateSupport::SourceOffenses(mut off) = file_support {
            offenses.append(&mut off)
        }
    }

    match offenses.is_empty() {
        true => CrateSupport::NoOffenseDetected,
        false => CrateSupport::SourceOffenses(offenses),
    }
}

enum Condition {
    Any,
    All,
    Not,
}

impl FromStr for Condition {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let out = match s {
            "any" => Self::Any,
            "all" => Self::All,
            "not" => Self::Not,
            other => {
                return Err(format!("invalid cfg condition: {other}"));
            }
        };
        Ok(out)
    }
}

enum Feature {
    Value(String),
    Set {
        condition: Condition,
        values: Vec<Feature>,
    },
}

impl Feature {
    fn activated_by(&self, feature: &str) -> bool {
        match self {
            Feature::Value(value) => feature == value,
            Feature::Set {
                condition: Condition::Not,
                ..
            } => false,
            Feature::Set { values, .. } => values.iter().any(|v| {
                if let Self::Value(value) = v {
                    return value == feature;
                }
                false
            }),
        }
    }
}

impl Parse for Feature {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let meta: Meta = input.parse()?;
        let meta_list = match meta {
            Meta::Path(path) => Err(input.error(format!("unexpected path: {path:?}"))),
            Meta::List(list) => Ok(list),
            Meta::NameValue(MetaNameValue {
                path,
                value,
                eq_token: _,
            }) if path.is_ident("feature") => {
                if let Expr::Lit(expr) = value
                    && let Lit::Str(feat) = expr.lit
                {
                    return Ok(Self::Value(feat.value()));
                }
                Err(input.error("invalid MetaNameValue"))
            }
            _ => Err(input.error("invalid MetaNameValue")),
        }?;
        let condition: Condition = meta_list
            .path
            .require_ident()?
            .to_string()
            .parse()
            .map_err(|e| input.error(e))?;
        let values: Vec<Feature> = meta_list
            .parse_args_with(Punctuated::<Feature, Token![,]>::parse_terminated)?
            .into_iter()
            .collect();
        Ok(Self::Set { condition, values })
    }
}

fn attr_has_std(attr: &syn::Attribute) -> bool {
    if !attr.path().is_ident("cfg") {
        return false;
    }
    match attr.parse_args::<Feature>() {
        Ok(feature) => feature.activated_by("std"),
        Err(_) => false,
    }
}

fn use_has_std(use_statement: &syn::ItemUse) -> bool {
    for attr in &use_statement.attrs {
        if attr_has_std(attr) {
            return true;
        }
    }
    false
}

fn check_source(source_path: &PathBuf, is_main_file: bool) -> CrateSupport {
    let mut file = File::open(source_path).expect("Unable to open file");

    let mut src = String::new();
    file.read_to_string(&mut src).expect("Unable to read file");

    let syntax = syn::parse_file(&src)
        .unwrap_or_else(|e| panic!("Unable to parse file: {e:?}, {}", source_path.display()));

    for attr in &syntax.attrs {
        if let Some(conditional_attr) = ConditionalAttribute::from_attribute(attr) {
            let no_std_ident: syn::Ident = syn::parse_quote!(no_std);
            if conditional_attr.attribute == no_std_ident {
                if let Some(required_feature) = conditional_attr.required_feature() {
                    let mut feature_name = required_feature.to_string();
                    feature_name = feature_name[1..feature_name.len() - 1].to_owned();
                    return CrateSupport::OnlyWithoutFeature(feature_name);
                }
            }
        }
    }

    let mut offenses = vec![];

    let use_statements: Vec<_> = syntax
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Use(item) => Some(item),
            _ => None,
        })
        .collect();

    let std_ident: syn::Ident = syn::parse_quote!(std);
    for use_statement in &use_statements {
        if use_has_std(use_statement) {
            continue;
        }
        match use_statement.tree {
            syn::UseTree::Path(ref first_path) => {
                let first_ident = &first_path.ident;
                if first_ident == &std_ident {
                    let stmt = UseStdStmt {
                        src_path: source_path.clone(),
                        #[cfg(feature = "proc_macro_spans")]
                        item_tree: use_statement.tree.clone(),
                    };
                    offenses.push(SourceOffense::UseStdStatement(stmt));
                }
            }
            _ => {
                // FIXME: #19 - ignore non-trivial use statements for now
            }
        }
    }

    if is_main_file {
        let always_no_std: syn::Attribute = syn::parse_quote!(#![no_std]);
        let contains_always_no_std = syntax.attrs.contains(&always_no_std);
        if !contains_always_no_std {
            let not_test_no_std: syn::Attribute =
                syn::parse_quote!(#![cfg_attr(not(test), no_std)]);
            let contains_not_test_no_std = syntax.attrs.contains(&not_test_no_std);
            if !contains_not_test_no_std {
                offenses.push(SourceOffense::MissingNoStdAttribute);
            }
        }
    }

    match offenses.is_empty() {
        true => CrateSupport::NoOffenseDetected,
        false => CrateSupport::SourceOffenses(offenses),
    }
}

/// Really hacky way of trying to find a replacment for a `use std::` statment.
///
/// Right now checks if `std` can be replaced by `core` in the following way:
/// - Find out directory of `rustdoc` via `rustup which rustdoc`
/// - Infer rust doc directory for that
/// - Try to find a file in `core` docs that would serve as replacment for `std` item
#[allow(dead_code)]
fn find_use_std_statement_replacement(path_parts: &[String]) -> Option<Vec<String>> {
    let rustup_output = std::process::Command::new("rustup")
        .args(vec!["which", "rustdoc"])
        .output()
        .expect("failed to execute rustup");
    let rustdoc_dir = String::from_utf8(rustup_output.stdout).unwrap();
    let mut doc_dir = PathBuf::from(&rustdoc_dir);
    doc_dir.pop();
    doc_dir = doc_dir.join("../share/doc/rust/html");

    let mut core_dir = doc_dir.join("core");
    for path_part in path_parts.iter().skip(1).take(path_parts.len() - 2) {
        core_dir = core_dir.join(path_part);
    }

    let glob_pattern = format!(
        "{}/*.{}.html",
        core_dir.to_str().unwrap(),
        path_parts.last().unwrap()
    );
    let mut glob_files = glob::glob(&glob_pattern).unwrap();
    if glob_files.next().is_some() {
        let replacement_path = vec!["core".to_owned()]
            .into_iter()
            .chain(path_parts.iter().skip(1).cloned())
            .collect();
        return Some(replacement_path);
    };

    // check for module index files, so that module use statments like `use std::ops`
    // are checked correctly
    let glob_pattern_index = format!(
        "{}/{}/index.html",
        core_dir.to_str().unwrap(),
        path_parts.last().unwrap()
    );
    let mut glob_files = glob::glob(&glob_pattern_index).unwrap();
    match glob_files.next().is_some() {
        true => {
            let replacement_path = vec!["core".to_owned()]
                .into_iter()
                .chain(path_parts.iter().skip(1).cloned())
                .collect();
            Some(replacement_path)
        }
        false => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_use_has_std_with_cfg_feature_std() {
        let code = r#"
            #[cfg(feature = "std")]
            use std::collections::HashMap;
        "#;
        let syntax = syn::parse_file(code).unwrap();
        let use_item = syntax.items.iter().find_map(|item| {
            if let syn::Item::Use(use_item) = item {
                Some(use_item)
            } else {
                None
            }
        }).unwrap();
        
        assert!(use_has_std(use_item), "use_has_std should return true for #[cfg(feature = \"std\")] use statement");
    }

    #[test]
    fn test_use_has_std_without_cfg() {
        let code = r#"
            use std::ops::Add;
        "#;
        let syntax = syn::parse_file(code).unwrap();
        let use_item = syntax.items.iter().find_map(|item| {
            if let syn::Item::Use(use_item) = item {
                Some(use_item)
            } else {
                None
            }
        }).unwrap();
        
        assert!(!use_has_std(use_item), "use_has_std should return false for use statement without cfg attribute");
    }

    #[test]
    fn test_use_has_std_with_different_cfg() {
        let code = r#"
            #[cfg(feature = "alloc")]
            use std::vec::Vec;
        "#;
        let syntax = syn::parse_file(code).unwrap();
        let use_item = syntax.items.iter().find_map(|item| {
            if let syn::Item::Use(use_item) = item {
                Some(use_item)
            } else {
                None
            }
        }).unwrap();
        
        assert!(!use_has_std(use_item), "use_has_std should return false for #[cfg(feature = \"alloc\")] use statement");
    }

    #[test]
    fn test_parse_actual_test_case() {
        let code = r#"
#![no_std]

// This use statement should be ignored by use_has_std because it has cfg(feature = "std")
#[cfg(feature = "std")]
use std::collections::HashMap;

// This use statement should be flagged because it doesn't have the cfg attribute
use std::ops::Add;

fn main() {
    #[cfg(feature = "std")]
    {
        let _map: HashMap<i32, i32> = HashMap::new();
    }
}
        "#;
        let syntax = syn::parse_file(code).unwrap();
        let use_items: Vec<_> = syntax.items.iter().filter_map(|item| {
            if let syn::Item::Use(use_item) = item {
                Some(use_item)
            } else {
                None
            }
        }).collect();
        
        assert_eq!(use_items.len(), 2, "Should have exactly 2 use statements");
        
        // First use statement should have cfg(feature = "std") and use_has_std should return true
        let first_use = use_items[0];
        assert!(use_has_std(first_use), "First use statement should have std cfg");
        
        // Second use statement should not have cfg and use_has_std should return false
        let second_use = use_items[1];
        assert!(!use_has_std(second_use), "Second use statement should not have std cfg");
    }
}
