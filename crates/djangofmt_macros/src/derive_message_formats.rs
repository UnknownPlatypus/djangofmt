//! `#[derive_message_formats]` attribute macro.
//!
//! Applied to a `Violation::message` impl, this parses the last expression of
//! the function body and extracts every static `"…".into()` / `format!("…").into()`
//! literal it could return, then emits a sibling `message_formats()` method
//! returning those literals as `&'static [&'static str]`.
//!
//! Powers the Message column of the rules table by giving the docs generator
//! a static view of each rule's user-facing message template.

use proc_macro2::TokenStream;
use quote::{ToTokens, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::token::{Dot, Paren};
use syn::{Block, Expr, ExprLit, ExprMethodCall, ItemFn, Lit, LitStr, Stmt};

pub fn derive(func: &ItemFn) -> TokenStream {
    let mut strings = quote!();

    if let Err(err) = parse_block(&func.block, &mut strings) {
        return err;
    }

    quote! {
        #func
        fn message_formats() -> &'static [&'static str] {
            &[#strings]
        }
    }
}

fn parse_block(block: &Block, strings: &mut TokenStream) -> Result<(), TokenStream> {
    let Some(Stmt::Expr(last, _)) = block.stmts.last() else {
        return Err(quote_spanned!(
            block.span() =>
            compile_error!("expected last statement in block to be an expression")
        ));
    };
    parse_expr(last, strings)
}

fn parse_expr(expr: &Expr, strings: &mut TokenStream) -> Result<(), TokenStream> {
    match expr {
        Expr::Macro(mac) if mac.mac.path.is_ident("format") => {
            let mut tokens = mac.mac.tokens.to_token_stream().into_iter();
            let Some(first_token) = tokens.next() else {
                return Err(quote_spanned!(
                    expr.span() => compile_error!("expected `format!` to have an argument")
                ));
            };
            if !first_token.to_string().contains('{') && tokens.next().is_none() {
                return Err(quote_spanned!(
                    expr.span() =>
                    compile_error!("prefer `String::to_string` over `format!` without arguments")
                ));
            }
            let format: LitStr =
                syn::parse2(first_token.into()).map_err(|err| err.to_compile_error())?;
            check_wording(&format)?;
            strings.extend(quote! { #format, });
            Ok(())
        }
        Expr::Block(block) => parse_block(&block.block, strings),
        Expr::If(expr) => {
            parse_block(&expr.then_branch, strings)?;
            if let Some((_, then)) = &expr.else_branch {
                parse_expr(then, strings)?;
            }
            Ok(())
        }
        Expr::Match(block) => {
            for arm in &block.arms {
                parse_expr(&arm.body, strings)?;
            }
            Ok(())
        }
        Expr::MethodCall(ExprMethodCall {
            method,
            receiver,
            attrs,
            dot_token,
            turbofish: None,
            paren_token,
            args,
        }) if *method == *"into"
            && attrs.is_empty()
            && args.is_empty()
            && *paren_token == Paren::default()
            && *dot_token == Dot::default() =>
        {
            if let Expr::Lit(ExprLit {
                lit: Lit::Str(ref literal_string),
                ..
            }) = **receiver
            {
                check_wording(literal_string)?;
                let str_token = literal_string.token();
                strings.extend(quote! { #str_token, });
                Ok(())
            } else {
                // `format!("…").into()`: recurse to reuse the `format!` arm.
                parse_expr(receiver, strings)
            }
        }
        _ => Err(quote_spanned!(
            expr.span() =>
            compile_error!("expected last expression to be a string literal or `format!` macro with `.into()`, or a `match` block")
        )),
    }
}

const MAX_MESSAGE_WORDS: usize = 12;

/// The reasoning belongs in `## Why is this bad?`, so a message stays a short phrase.
fn check_wording(message: &LitStr) -> Result<(), TokenStream> {
    let value = message.value();
    let error = if value.ends_with('.') {
        "end the message on its last word, without a period"
    } else if value.split_whitespace().count() > MAX_MESSAGE_WORDS {
        "keep the message to a dozen words: the reasoning belongs in `## Why is this bad?`"
    } else {
        return Ok(());
    };
    Err(quote_spanned!(message.span() => compile_error!(#error);))
}
