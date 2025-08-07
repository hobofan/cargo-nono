use proc_macro2;
use proc_macro2::TokenTree;

use crate::check_source::*;
use crate::ext::*;

#[derive(Debug, PartialEq, Eq)]
pub enum CrateSupport {
    OnlyWithoutFeature(String),
    /// proc macros are not actually linked, so they don't hinder no_std support
    ProcMacro,
    SourceOffenses(Vec<SourceOffense>),
    NoOffenseDetected,
}

#[derive(Debug)]
pub struct ConditionalAttribute {
    condition: proc_macro2::TokenStream,
    pub attribute: syn::Ident,
}

impl ConditionalAttribute {
    pub fn from_attribute(attr: &syn::Attribute) -> Option<Self> {
        let cfg_attr_path: syn::Path = syn::parse_quote!(cfg_attr);
        if attr.path() == &cfg_attr_path {
            if let syn::Meta::List(ref meta_list) = &attr.meta {
                let tokens = &meta_list.tokens;
                // Parse the tokens directly since they're already in the format we need
                let mut token_iter = tokens.clone().into_iter();
                
                // Collect condition tokens until we hit a comma
                let mut condition_tokens = Vec::new();
                let mut gated_attr_ident = None;
                
                while let Some(token) = token_iter.next() {
                    match &token {
                        TokenTree::Punct(punct) if punct.as_char() == ',' => {
                            // Found the separator, next should be the gated attribute
                            if let Some(TokenTree::Ident(ident)) = token_iter.next() {
                                gated_attr_ident = Some(ident.clone());
                                break;
                            }
                        }
                        _ => {
                            condition_tokens.push(token);
                        }
                    }
                }

                if let Some(gated_attr_ident) = gated_attr_ident {
                    let mut condition = proc_macro2::TokenStream::new();
                    condition.extend(condition_tokens);

                    return Some(ConditionalAttribute {
                        condition,
                        attribute: gated_attr_ident,
                    });
                }
            }
        }
        return None;
    }

    pub fn required_feature(&self) -> Option<proc_macro2::Literal> {
        let not_ident: syn::Ident = syn::parse_quote!(not);
        let feature_ident: syn::Ident = syn::parse_quote!(feature);
        let equal_punct: proc_macro2::Punct = syn::parse_quote!(=);

        let mut ts = self.condition.clone().into_iter();
        if let Some(TokenTree::Ident(not_ident_parsed)) = ts.next() {
            if not_ident == not_ident_parsed {
                if let Some(TokenTree::Group(group_parsed)) = ts.next() {
                    let mut group_stream = group_parsed.stream().into_iter();
                    let feat_ident = group_stream.next();
                    let eq_punct = group_stream.next();
                    let required_literal = group_stream.next();

                    if let (
                        Some(TokenTree::Ident(feat_ident_parsed)),
                        Some(TokenTree::Punct(equal_punct_parsed)),
                        Some(TokenTree::Literal(req_literal)),
                    ) = (feat_ident, eq_punct, required_literal)
                    {
                        if feature_ident == feat_ident_parsed
                            && equal_punct.as_char() == equal_punct_parsed.as_char()
                        {
                            return Some(req_literal);
                        }
                    }
                }
            }
        }
        return None;
    }
}

pub struct CheckResult {
    pub package_name: String,
    pub support: CrateSupport,
    pub active_features: Vec<Feature>,
}

impl CheckResult {
    pub fn no_std_itself(&self) -> bool {
        match self.support {
            CrateSupport::ProcMacro => true,
            CrateSupport::OnlyWithoutFeature(ref feature) => !self.is_feature_active(feature),
            CrateSupport::NoOffenseDetected => true,
            CrateSupport::SourceOffenses(_) => false,
        }
    }

    pub fn is_feature_active(&self, feature: &str) -> bool {
        self.find_active_feature_by_name(feature).is_some()
    }

    pub fn find_active_feature_by_name(&self, feature: &str) -> Option<&Feature> {
        self.active_features.iter().find(|n| &n.name == feature)
    }
}
