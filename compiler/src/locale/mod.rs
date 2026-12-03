// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Localized diagnostics, keyed by error code.
//!
//! The compiler builds every diagnostic in English. For a person reading a terminal, the driver
//! translates it before printing: the code (`E0501`) stays the same in every language, and the
//! message, labels, notes and help are looked up in a table of templates. A template is the
//! English text with `{}` where the compiler inserts names and types; the translation puts the
//! same pieces in its own order (`{0}`, `{1}`, ...). A message without a translation keeps its
//! English text under the translated title of its code, so nothing is ever lost.
//!
//! Machine output (`--json`) stays in English: agents key on the code.
//!
//! The language comes from `SIGRA_LANG` (`es` or `en`); English is the default. The system
//! locale (`LANG`) is not consulted, so that scripts see the same output on every machine.

mod es;

use crate::diag::{Diagnostic, Fix};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Es,
}

impl Lang {
    /// `es`, `es_MX.UTF-8`, `es-419`, `spanish` → Spanish; `en`, `C`, `` → English.
    pub fn parse(s: &str) -> Option<Lang> {
        let s = s.trim().to_ascii_lowercase();
        let base = s.split(|c: char| c == '_' || c == '-' || c == '.').next().unwrap_or("");
        match base {
            "es" | "spanish" | "español" | "espanol" => Some(Lang::Es),
            "en" | "english" | "c" | "posix" | "" => Some(Lang::En),
            _ => None,
        }
    }

    /// The language of human-facing output: `SIGRA_LANG`, or English.
    pub fn from_env() -> Lang {
        std::env::var("SIGRA_LANG").ok().and_then(|v| Lang::parse(&v)).unwrap_or(Lang::En)
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
        }
    }
}

/// The words of the terminal format.
pub struct Words {
    pub error: &'static str,
    pub warning: &'static str,
    pub note: &'static str,
    pub help: &'static str,
    pub fix: &'static str,
}

pub fn words(lang: Lang) -> Words {
    match lang {
        Lang::En => Words { error: "error", warning: "warning", note: "note", help: "help", fix: "fix" },
        Lang::Es => Words { error: "error", warning: "aviso", note: "nota", help: "ayuda", fix: "arreglo" },
    }
}

/// The title of an error code.
pub fn title(code: &str, lang: Lang) -> &'static str {
    match lang {
        Lang::En => crate::codes::title(code),
        Lang::Es => es::CODES.iter().find(|c| c.0.eq_ignore_ascii_case(code)).map(|c| c.1).unwrap_or_else(|| crate::codes::title(code)),
    }
}

/// The long explanation of an error code, as `sigra explain` prints it.
pub fn explanation(code: &str, lang: Lang) -> Option<&'static str> {
    let en = crate::codes::lookup(code)?;
    Some(match lang {
        Lang::En => en.explanation,
        Lang::Es => es::CODES.iter().find(|c| c.0 == en.code).map(|c| c.2).unwrap_or(en.explanation),
    })
}

/// "N errors found" after a failed compilation.
pub fn errors_found(n: usize, lang: Lang) -> String {
    match lang {
        Lang::En => format!("{} error{} found", n, if n == 1 { "" } else { "s" }),
        Lang::Es => format!("{} error{} encontrado{}", n, if n == 1 { "" } else { "es" }, if n == 1 { "" } else { "s" }),
    }
}

/// Translate a message of the given code. `None` when the table has no template for it.
pub fn message(code: &str, text: &str, lang: Lang) -> Option<String> {
    match lang {
        Lang::En => Some(text.to_string()),
        Lang::Es => translate(es::MESSAGES.iter().filter(|m| m.0 == code).map(|m| (m.1, m.2)), text),
    }
}

/// Translate a label, note, help or fix text. `None` when the table has no template for it.
pub fn text(text: &str, lang: Lang) -> Option<String> {
    match lang {
        Lang::En => Some(text.to_string()),
        Lang::Es => translate(es::TEXTS.iter().copied(), text),
    }
}

/// The diagnostic in the given language. The code, the spans and the fix's replacement text stay
/// the same; a text without a translation stays in English.
pub fn localize(d: &Diagnostic, lang: Lang) -> Diagnostic {
    if lang == Lang::En {
        return d.clone();
    }
    let t = |s: &str| text(s, lang).unwrap_or_else(|| s.to_string());
    let mut out = d.clone();
    let mut notes = Vec::new();
    out.message = match message(d.code, &d.message, lang) {
        Some(m) => m,
        None => {
            // no template: the translated title, with the English message kept as a note
            notes.push(format!("{}: {}", original_message(lang), d.message));
            title(d.code, lang).to_string()
        }
    };
    out.label = d.label.as_deref().map(t);
    out.secondary = d.secondary.iter().map(|(s, x)| (*s, t(x))).collect();
    notes.extend(d.notes.iter().map(|n| t(n)));
    out.notes = notes;
    out.help = d.help.as_deref().map(t);
    out.fix = d.fix.as_ref().map(|f| Fix { span: f.span, replacement: f.replacement.clone(), message: t(&f.message) });
    out
}

fn original_message(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "original message",
        Lang::Es => "mensaje original, en inglés",
    }
}

/// Whether every text of the diagnostic has a translation (used by the coverage test).
pub fn fully_translated(d: &Diagnostic, lang: Lang) -> Result<(), String> {
    if message(d.code, &d.message, lang).is_none() {
        return Err(format!("message {}: {}", d.code, d.message));
    }
    let all = d.label.iter().chain(d.secondary.iter().map(|(_, s)| s)).chain(d.notes.iter()).chain(d.help.iter()).chain(d.fix.iter().map(|f| &f.message));
    for s in all {
        if text(s, lang).is_none() {
            return Err(format!("text: {}", s));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// templates

/// A piece of a template: literal text, or a hole.
#[derive(Debug, PartialEq)]
enum Piece<'a> {
    Lit(&'a str),
    /// `{}` (the next hole), `{N}` (hole N), `{N?yes}` or `{N?yes:no}` (text depending on
    /// whether hole N is empty).
    Hole { index: Option<usize>, cond: Option<(&'a str, &'a str)> },
}

/// Split a template. Holes are exactly `{}`, `{N}`, `{N?...}`, `{:?}` and `{:e}`; every other
/// brace is literal text.
fn pieces(t: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut lit = 0;
    let mut i = 0;
    let b = t.as_bytes();
    while i < b.len() {
        if b[i] == b'{' {
            if let Some(len) = t[i..].find('}') {
                let inner = &t[i + 1..i + len];
                let hole = if inner.is_empty() || inner == ":?" || inner == ":e" {
                    Some(Piece::Hole { index: None, cond: None })
                } else {
                    let (num, rest) = inner.split_at(inner.find(|c: char| !c.is_ascii_digit()).unwrap_or(inner.len()));
                    match (num.parse::<usize>(), rest) {
                        (Ok(n), "") => Some(Piece::Hole { index: Some(n), cond: None }),
                        (Ok(n), r) if r.starts_with('?') => {
                            let r = &r[1..];
                            let (yes, no) = r.split_once(':').unwrap_or((r, ""));
                            Some(Piece::Hole { index: Some(n), cond: Some((yes, no)) })
                        }
                        _ => None,
                    }
                };
                if let Some(h) = hole {
                    if lit < i {
                        out.push(Piece::Lit(&t[lit..i]));
                    }
                    out.push(h);
                    i += len + 1;
                    lit = i;
                    continue;
                }
            }
        }
        i += 1;
    }
    if lit < t.len() {
        out.push(Piece::Lit(&t[lit..]));
    }
    out
}

/// Match `text` against an English template; returns the holes' values.
fn holes(template: &str, text: &str) -> Option<Vec<String>> {
    let ps = pieces(template);
    let mut got = Vec::new();
    if fit(&ps, text, &mut got) {
        Some(got)
    } else {
        None
    }
}

fn fit(ps: &[Piece], text: &str, got: &mut Vec<String>) -> bool {
    match ps.first() {
        None => text.is_empty(),
        Some(Piece::Lit(l)) => text.starts_with(l) && fit(&ps[1..], &text[l.len()..], got),
        Some(Piece::Hole { .. }) => {
            // the hole takes the shortest text after which the rest fits
            let next = match ps.get(1) {
                None => {
                    got.push(text.to_string());
                    return true;
                }
                Some(Piece::Lit(l)) => *l,
                Some(Piece::Hole { .. }) => "",
            };
            let mut from = 0;
            while let Some(k) = text[from..].find(next) {
                let at = from + k;
                let base = got.len();
                got.push(text[..at].to_string());
                if fit(&ps[1..], &text[at..], got) {
                    return true;
                }
                // drop whatever the failed attempt captured
                got.truncate(base);
                from = at + text[at..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                if from > text.len() {
                    break;
                }
            }
            false
        }
    }
}

/// Fill a translated template with the holes' values.
fn fill(template: &str, values: &[String]) -> String {
    let mut out = String::new();
    let mut next = 0;
    for p in pieces(template) {
        match p {
            Piece::Lit(l) => out.push_str(l),
            Piece::Hole { index, cond } => {
                let i = index.unwrap_or_else(|| {
                    next += 1;
                    next - 1
                });
                let v = values.get(i).map(|s| s.as_str()).unwrap_or("");
                match cond {
                    Some((yes, no)) => out.push_str(if v.is_empty() { no } else { yes }),
                    None => out.push_str(&hole_value(v)),
                }
            }
        }
    }
    out
}

/// A hole's value is code (kept as is), or one of the compiler's English phrases.
fn hole_value(v: &str) -> String {
    es::PHRASES.iter().find(|p| p.0 == v).map(|p| p.1.to_string()).unwrap_or_else(|| v.to_string())
}

/// The best template for `text`: of those that match, the one with the most literal text.
fn translate<'a>(table: impl Iterator<Item = (&'a str, &'a str)>, text: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for (en, tr) in table {
        if let Some(vals) = holes(en, text) {
            let weight: usize = pieces(en).iter().map(|p| if let Piece::Lit(l) = p { l.len() } else { 0 }).sum();
            if best.as_ref().map_or(true, |b| weight > b.0) {
                // the holes of a nested template ("`x` was moved") translate as phrases too
                best = Some((weight, fill(tr, &vals)));
            }
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_match_and_fill() {
        assert_eq!(holes("`{}` takes {} argument{}, but {} were given", "`f` takes 2 arguments, but 1 were given").unwrap(), vec!["f", "2", "s", "1"]);
        assert_eq!(holes("missing field{} {} in `{}`", "missing field `y` in `Point`").unwrap(), vec!["", "`y`", "Point"]);
        assert_eq!(fill("falta{0?n} {0?los campos:el campo} {1} en `{2}`", &["".into(), "`y`".into(), "Point".into()]), "falta el campo `y` en `Point`");
        assert_eq!(fill("falta{0?n} {0?los campos:el campo} {1} en `{2}`", &["s".into(), "`x`, `y`".into(), "P".into()]), "faltan los campos `x`, `y` en `P`");
        assert!(holes("expected `{` to start the test, found {}", "expected `{` to start the test, found end of file").is_some());
        assert_eq!(message("E0201", "expected `{` to start the test, found end of file", Lang::Es).unwrap(), "se esperaba `{` para empezar la prueba, pero se encontró el fin del archivo");
    }

    #[test]
    fn the_most_specific_template_wins() {
        let m = message("E0413", "variant `Circle` holds 1 value, but the pattern has 2", Lang::Es).unwrap();
        assert_eq!(m, "la variante `Circle` contiene 1 valor, pero el patrón tiene 2");
        let m = message("E0610", "calling `fgetc`, a foreign function that takes a raw pointer, needs an `unsafe` block", Lang::Es).unwrap();
        assert!(m.starts_with("llamar a `fgetc`"), "{}", m);
    }

    #[test]
    fn every_code_has_a_spanish_title_and_explanation() {
        let es: Vec<&str> = es::CODES.iter().map(|c| c.0).collect();
        let en: Vec<&str> = crate::codes::CODES.iter().map(|c| c.code).collect();
        assert_eq!(es, en, "the Spanish index must list the same codes in the same order");
        for c in es::CODES {
            assert!(!c.1.is_empty() && !c.2.is_empty(), "{} needs a title and an explanation", c.0);
        }
    }

    #[test]
    fn spanish_templates_use_the_holes_of_the_english_ones() {
        let count = |t: &str| pieces(t).iter().filter(|p| matches!(p, Piece::Hole { .. })).count();
        let used = |t: &str| {
            let mut n = 0;
            let mut seen = std::collections::BTreeSet::new();
            for p in pieces(t) {
                if let Piece::Hole { index, .. } = p {
                    match index {
                        Some(i) => {
                            seen.insert(i);
                        }
                        None => {
                            seen.insert(n);
                            n += 1;
                        }
                    }
                }
            }
            seen
        };
        for (code, en, tr) in es::MESSAGES.iter().map(|m| (m.0, m.1, m.2)).chain(es::TEXTS.iter().map(|t| ("", t.0, t.1))) {
            let n = count(en);
            let u = used(tr);
            assert!(u.iter().all(|i| *i < n), "{} {:?}: the translation uses a hole the English text does not have", code, en);
            // every hole that carries a name or a type must appear in the translation
            assert!(u.len() + 1 >= n || n == 0, "{} {:?}: the translation drops holes", code, en);
        }
        for m in es::MESSAGES {
            assert!(crate::codes::lookup(m.0).is_some(), "unknown code {}", m.0);
        }
    }

    #[test]
    fn language_names() {
        assert_eq!(Lang::parse("es_MX.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::parse("es-419"), Some(Lang::Es));
        assert_eq!(Lang::parse("en"), Some(Lang::En));
        assert_eq!(Lang::parse("C"), Some(Lang::En));
        assert_eq!(Lang::parse("fr"), None);
    }
}
