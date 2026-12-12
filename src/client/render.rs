//! Render rustdoc JSON functions and types as Rust source text, so tools can
//! return `fn route(self, path: &str, method_router: MethodRouter<S>) -> Self`
//! instead of deeply nested JSON.

use rustdoc_types::{
    Abi, AssocItemConstraint, AssocItemConstraintKind, Crate, DynTrait, Function, FunctionHeader,
    FunctionPointer, GenericArg, GenericArgs, GenericBound, GenericParamDef, GenericParamDefKind,
    Generics, Id, Impl, Item, ItemEnum, MacroKind, Path, PreciseCapturingArg, StructKind, Term,
    TraitBoundModifier, Type, VariantKind, Visibility, WherePredicate,
};

/// `fn name<..>(..) -> .. where ..`, including `const`/`async`/`unsafe`/`extern`.
pub(crate) fn function(name: &str, f: &Function) -> String {
    let mut out = header(&f.header);
    out.push_str("fn ");
    out.push_str(name);
    out.push_str(&generic_params(&f.generics));
    let mut inputs: Vec<String> = f.sig.inputs.iter().map(|(n, t)| input(n, t)).collect();
    if f.sig.is_c_variadic {
        inputs.push("...".to_string());
    }
    out.push_str(&format!("({})", inputs.join(", ")));
    if let Some(output) = &f.sig.output {
        out.push_str(&format!(" -> {}", ty(output)));
    }
    out.push_str(&where_clause(&f.generics));
    out
}

/// `impl<..> Trait for Type where ..`, including `unsafe` and `!Trait`.
pub(crate) fn impl_header(imp: &Impl) -> String {
    let mut out = String::new();
    if imp.is_unsafe {
        out.push_str("unsafe ");
    }
    out.push_str("impl");
    // Impl generics can't have defaults; auto-trait impls copy them from the type.
    let mut generics = imp.generics.clone();
    for param in &mut generics.params {
        match &mut param.kind {
            GenericParamDefKind::Type { default, .. } => *default = None,
            GenericParamDefKind::Const { default, .. } => *default = None,
            GenericParamDefKind::Lifetime { .. } => {}
        }
    }
    out.push_str(&generic_params(&generics));
    out.push(' ');
    if let Some(trait_) = &imp.trait_ {
        if imp.is_negative {
            out.push('!');
        }
        out.push_str(&format!("{} for ", path(trait_)));
    }
    // Blanket impls are copied onto each type with `for_` set to that type;
    // `blanket_impl` holds the type actually written (`for T`).
    out.push_str(&ty(imp.blanket_impl.as_ref().unwrap_or(&imp.for_)));
    out.push_str(&where_clause(&imp.generics));
    out
}

/// The declaration of a struct, enum, union, trait, type alias, constant,
/// static or macro as Rust source: fields and variants are listed, bodies
/// and private fields are not. `None` for other kinds (modules, impls, ...).
pub(crate) fn declaration(docs: &Crate, item: &Item) -> Option<String> {
    let name = item.name.as_deref()?;
    let field = |id: &Id| {
        let field = docs.index.get(id)?;
        match (&field.inner, &field.visibility) {
            // Enum variant fields have `Default` visibility: public with the enum.
            (ItemEnum::StructField(t), Visibility::Public | Visibility::Default) => {
                Some((field.name.as_deref(), ty(t)))
            }
            _ => None,
        }
    };
    // `{ pub a: A, /* private fields */ }`, one per line.
    let named_fields = |fields: &[Id], stripped: bool, indent: &str| {
        let mut lines: Vec<String> = fields
            .iter()
            .filter_map(field)
            .map(|(name, t)| format!("{indent}    pub {}: {t},", name.unwrap_or("_")))
            .collect();
        if stripped || lines.len() < fields.len() {
            lines.push(format!("{indent}    /* private fields */"));
        }
        format!(" {{\n{}\n{indent}}}", lines.join("\n"))
    };
    // `(pub A, _)`: `_` for private or stripped fields.
    let tuple_fields = |fields: &[Option<Id>], public: &str| {
        let fields: Vec<String> = fields
            .iter()
            .map(|id| match id.as_ref().and_then(field) {
                Some((_, t)) => format!("{public}{t}"),
                None => "_".to_string(),
            })
            .collect();
        format!("({})", fields.join(", "))
    };
    // `Name(A, B) = 3` or `Name { a: A }`, without the trailing comma.
    let variant = |v: &Item, indent: &str| {
        let ItemEnum::Variant(variant) = &v.inner else {
            return None;
        };
        let name = v.name.as_deref()?;
        let body = match &variant.kind {
            VariantKind::Plain => String::new(),
            VariantKind::Tuple(fields) => tuple_fields(fields, ""),
            VariantKind::Struct {
                fields,
                has_stripped_fields,
            } => named_fields(fields, *has_stripped_fields, indent).replace("    pub ", "    "),
        };
        let discriminant = variant
            .discriminant
            .as_ref()
            .map(|d| format!(" = {}", d.expr))
            .unwrap_or_default();
        Some(format!("{name}{body}{discriminant}"))
    };
    let decl = match &item.inner {
        ItemEnum::Struct(s) => {
            let head = format!("pub struct {name}{}", generic_params(&s.generics));
            let wc = where_clause(&s.generics);
            match &s.kind {
                StructKind::Unit => format!("{head}{wc};"),
                StructKind::Tuple(fields) => format!("{head}{}{wc};", tuple_fields(fields, "pub ")),
                StructKind::Plain {
                    fields,
                    has_stripped_fields,
                } => format!(
                    "{head}{wc}{}",
                    named_fields(fields, *has_stripped_fields, "")
                ),
            }
        }
        ItemEnum::Union(u) => format!(
            "pub union {name}{}{}{}",
            generic_params(&u.generics),
            where_clause(&u.generics),
            named_fields(&u.fields, u.has_stripped_fields, "")
        ),
        ItemEnum::Enum(e) => {
            let mut lines: Vec<String> = e
                .variants
                .iter()
                .filter_map(|id| docs.index.get(id))
                .filter_map(|v| Some(format!("    {},", variant(v, "    ")?)))
                .collect();
            if e.has_stripped_variants {
                lines.push("    /* private variants */".to_string());
            }
            format!(
                "pub enum {name}{}{} {{\n{}\n}}",
                generic_params(&e.generics),
                where_clause(&e.generics),
                lines.join("\n")
            )
        }
        ItemEnum::Trait(t) => {
            let supertraits = if t.bounds.is_empty() {
                String::new()
            } else {
                format!(": {}", bounds(&t.bounds))
            };
            let members: Vec<String> = t
                .items
                .iter()
                .filter_map(|id| docs.index.get(id))
                .filter_map(|member| match &member.inner {
                    ItemEnum::Function(f) => {
                        Some(format!("    {};", function(member.name.as_deref()?, f)))
                    }
                    _ => Some(format!("    {}", assoc_item(member)?)),
                })
                .collect();
            let body = if members.is_empty() {
                " {}".to_string()
            } else {
                format!(" {{\n{}\n}}", members.join("\n"))
            };
            format!(
                "pub {}{}trait {name}{}{supertraits}{}{body}",
                if t.is_unsafe { "unsafe " } else { "" },
                if t.is_auto { "auto " } else { "" },
                generic_params(&t.generics),
                where_clause(&t.generics),
            )
        }
        ItemEnum::TypeAlias(a) => format!(
            "pub type {name}{}{} = {};",
            generic_params(&a.generics),
            where_clause(&a.generics),
            ty(&a.type_)
        ),
        ItemEnum::Constant { type_, const_ } => {
            format!("pub const {name}: {} = {};", ty(type_), const_.expr)
        }
        ItemEnum::Static(st) => format!(
            "pub static {}{name}: {};",
            if st.is_mutable { "mut " } else { "" },
            ty(&st.type_)
        ),
        ItemEnum::Macro(source) => source.clone(),
        // How it's used, with the helper attributes a derive accepts.
        ItemEnum::ProcMacro(pm) => match pm.kind {
            MacroKind::Bang => format!("{name}!(...)"),
            MacroKind::Attr => format!("#[{name}]"),
            MacroKind::Derive if pm.helpers.is_empty() => format!("#[derive({name})]"),
            MacroKind::Derive => format!(
                "#[derive({name})] // helper attributes: {}",
                pm.helpers
                    .iter()
                    .map(|h| format!("#[{h}]"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        },
        // Its contents are what `list_module` returns.
        ItemEnum::Module(_) => format!("pub mod {name};"),
        ItemEnum::Variant(_) => variant(item, "")?,
        ItemEnum::AssocType { .. } | ItemEnum::AssocConst { .. } => assoc_item(item)?,
        ItemEnum::StructField(t) => format!("{}{name}: {}", visibility(item), ty(t)),
        _ => return None,
    };
    Some(decl)
}

/// `crate::header::HeaderMap` as written in http's source means http's own
/// item; outside the crate that reads `http::header::HeaderMap`.
pub(crate) fn name_crate(docs: &Crate, rendered: String) -> String {
    let Some(krate) = docs
        .paths
        .get(&docs.root)
        .and_then(|root| root.path.first())
    else {
        return rendered;
    };
    let mut out = String::with_capacity(rendered.len());
    let mut rest = rendered.as_str();
    while let Some(at) = rest.find("crate::") {
        // Not the end of a longer name (`my_crate::`, `$crate::`).
        let part_of_name = rest[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$');
        out.push_str(&rest[..at]);
        out.push_str(if part_of_name { "crate" } else { krate });
        out.push_str("::");
        rest = &rest[at + "crate::".len()..];
    }
    out.push_str(rest);
    out
}

/// `type Name: Bound = Default;` or `const NAME: Type = value;`, as in a
/// trait or impl.
fn assoc_item(item: &Item) -> Option<String> {
    let name = item.name.as_deref()?;
    let vis = visibility(item);
    Some(match &item.inner {
        ItemEnum::AssocType {
            generics,
            bounds: b,
            type_,
            ..
        } => {
            let b = if b.is_empty() {
                String::new()
            } else {
                format!(": {}", bounds(b))
            };
            let default = type_.as_ref().map(|t| format!(" = {}", ty(t)));
            format!(
                "{vis}type {name}{}{b}{}{};",
                generic_params(generics),
                where_clause(generics),
                default.unwrap_or_default()
            )
        }
        ItemEnum::AssocConst { type_, value, .. } => {
            // rustdoc writes `_` for values it doesn't show.
            let value = value
                .as_deref()
                .filter(|v| *v != "_")
                .map(|v| format!(" = {v}"));
            format!(
                "{vis}const {name}: {}{};",
                ty(type_),
                value.unwrap_or_default()
            )
        }
        _ => return None,
    })
}

/// `pub ` for public items; trait members and enum fields have none.
fn visibility(item: &Item) -> &'static str {
    match item.visibility {
        Visibility::Public => "pub ",
        _ => "",
    }
}

/// `<A, B: Bound>`, or empty. `impl Trait` arguments show up as synthetic
/// params; the argument type already says `impl Trait`.
fn generic_params(generics: &Generics) -> String {
    let params: Vec<String> = generics
        .params
        .iter()
        .filter(|p| {
            !matches!(
                p.kind,
                GenericParamDefKind::Type {
                    is_synthetic: true,
                    ..
                }
            )
        })
        .map(generic_param)
        .collect();
    if params.is_empty() {
        String::new()
    } else {
        format!("<{}>", params.join(", "))
    }
}

fn where_clause(generics: &Generics) -> String {
    if generics.where_predicates.is_empty() {
        String::new()
    } else {
        format!(
            " where {}",
            join(generics.where_predicates.iter().map(where_predicate))
        )
    }
}

fn header(h: &FunctionHeader) -> String {
    let mut out = String::new();
    if h.is_const {
        out.push_str("const ");
    }
    if h.is_async {
        out.push_str("async ");
    }
    if h.is_unsafe {
        out.push_str("unsafe ");
    }
    let (abi, unwind) = match &h.abi {
        Abi::Rust => return out,
        Abi::Other(abi) => (abi.as_str(), false),
        Abi::C { unwind } => ("C", *unwind),
        Abi::Cdecl { unwind } => ("cdecl", *unwind),
        Abi::Stdcall { unwind } => ("stdcall", *unwind),
        Abi::Fastcall { unwind } => ("fastcall", *unwind),
        Abi::Aapcs { unwind } => ("aapcs", *unwind),
        Abi::Win64 { unwind } => ("win64", *unwind),
        Abi::SysV64 { unwind } => ("sysv64", *unwind),
        Abi::System { unwind } => ("system", *unwind),
    };
    let unwind = if unwind { "-unwind" } else { "" };
    out.push_str(&format!("extern \"{abi}{unwind}\" "));
    out
}

/// `self`, `&self`, `&'a mut self`, or `name: Type`.
fn input(name: &str, t: &Type) -> String {
    let is_self = |t: &Type| matches!(t, Type::Generic(g) if g == "Self");
    if name == "self" {
        match t {
            t if is_self(t) => return "self".to_string(),
            Type::BorrowedRef {
                lifetime,
                is_mutable,
                type_,
            } if is_self(type_) => return format!("&{}self", ref_prefix(lifetime, *is_mutable)),
            _ => {}
        }
    }
    format!("{name}: {}", ty(t))
}

fn ref_prefix(lifetime: &Option<String>, is_mutable: bool) -> String {
    let lifetime = lifetime
        .as_ref()
        .map(|l| format!("{l} "))
        .unwrap_or_default();
    let mutability = if is_mutable { "mut " } else { "" };
    format!("{lifetime}{mutability}")
}

pub(crate) fn ty(t: &Type) -> String {
    match t {
        Type::ResolvedPath(p) => path(p),
        Type::DynTrait(d) => dyn_trait(d),
        Type::Generic(name) | Type::Primitive(name) => name.clone(),
        Type::FunctionPointer(fp) => function_pointer(fp),
        Type::Tuple(types) if types.len() == 1 => format!("({},)", ty(&types[0])),
        Type::Tuple(types) => format!("({})", join(types.iter().map(ty))),
        Type::Slice(t) => format!("[{}]", ty(t)),
        Type::Array { type_, len } => format!("[{}; {len}]", ty(type_)),
        Type::Pat {
            type_,
            __pat_unstable_do_not_use: pat,
        } => format!("{} is {pat}", ty(type_)),
        Type::ImplTrait(b) => format!("impl {}", bounds(b)),
        Type::Infer => "_".to_string(),
        Type::RawPointer { is_mutable, type_ } => {
            let mutability = if *is_mutable { "mut" } else { "const" };
            format!("*{mutability} {}", ty(type_))
        }
        Type::BorrowedRef {
            lifetime,
            is_mutable,
            type_,
        } => {
            let inner = match &**type_ {
                // `&dyn A + B` doesn't parse; it needs parentheses.
                Type::DynTrait(d) if d.traits.len() > 1 || d.lifetime.is_some() => {
                    format!("({})", dyn_trait(d))
                }
                t => ty(t),
            };
            format!("&{}{inner}", ref_prefix(lifetime, *is_mutable))
        }
        Type::QualifiedPath {
            name,
            args,
            self_type,
            trait_,
        } => {
            let args = args.as_deref().map(generic_args).unwrap_or_default();
            match trait_ {
                // `Self::Item` / `T::Item` shorthand comes with an empty trait path.
                Some(trait_) if !trait_.path.is_empty() => {
                    format!("<{} as {}>::{name}{args}", ty(self_type), path(trait_))
                }
                _ => format!("{}::{name}{args}", ty(self_type)),
            }
        }
    }
}

fn path(p: &Path) -> String {
    let args = p.args.as_deref().map(generic_args).unwrap_or_default();
    // Paths from macro expansions (`#[derive(Debug)]`) start with `$crate::`,
    // which isn't valid outside the macro: `$crate::fmt::Formatter`.
    let path = p.path.strip_prefix("$crate::").unwrap_or(&p.path);
    format!("{path}{args}")
}

fn generic_args(args: &GenericArgs) -> String {
    match args {
        GenericArgs::AngleBracketed { args, constraints } => {
            if args.is_empty() && constraints.is_empty() {
                return String::new();
            }
            let args = args.iter().map(generic_arg);
            let constraints = constraints.iter().map(constraint);
            format!("<{}>", join(args.chain(constraints)))
        }
        GenericArgs::Parenthesized { inputs, output } => {
            let output = output
                .as_ref()
                .map(|o| format!(" -> {}", ty(o)))
                .unwrap_or_default();
            format!("({}){output}", join(inputs.iter().map(ty)))
        }
        GenericArgs::ReturnTypeNotation => "(..)".to_string(),
    }
}

fn generic_arg(arg: &GenericArg) -> String {
    match arg {
        GenericArg::Lifetime(l) => l.clone(),
        GenericArg::Type(t) => ty(t),
        GenericArg::Const(c) => c.expr.clone(),
        GenericArg::Infer => "_".to_string(),
    }
}

fn constraint(c: &AssocItemConstraint) -> String {
    let args = c.args.as_deref().map(generic_args).unwrap_or_default();
    match &c.binding {
        AssocItemConstraintKind::Equality(t) => format!("{}{args} = {}", c.name, term(t)),
        AssocItemConstraintKind::Constraint(b) => format!("{}{args}: {}", c.name, bounds(b)),
    }
}

fn term(t: &Term) -> String {
    match t {
        Term::Type(t) => ty(t),
        Term::Constant(c) => c.expr.clone(),
    }
}

fn bounds(bounds: &[GenericBound]) -> String {
    bounds
        .iter()
        .map(|b| match b {
            GenericBound::TraitBound {
                trait_,
                generic_params,
                modifier,
            } => {
                let modifier = match modifier {
                    TraitBoundModifier::None => "",
                    TraitBoundModifier::Maybe => "?",
                    TraitBoundModifier::MaybeConst => "~const ",
                };
                format!(
                    "{}{modifier}{}",
                    higher_ranked(generic_params),
                    path(trait_)
                )
            }
            GenericBound::Outlives(l) => l.clone(),
            GenericBound::Use(args) => {
                let args = args.iter().map(|a| match a {
                    PreciseCapturingArg::Lifetime(name) | PreciseCapturingArg::Param(name) => {
                        name.clone()
                    }
                });
                format!("use<{}>", join(args))
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// `for<'a> ` for higher-ranked bounds, empty otherwise.
fn higher_ranked(params: &[GenericParamDef]) -> String {
    if params.is_empty() {
        String::new()
    } else {
        format!("for<{}> ", join(params.iter().map(generic_param)))
    }
}

fn dyn_trait(d: &DynTrait) -> String {
    let mut parts: Vec<String> = d
        .traits
        .iter()
        .map(|t| format!("{}{}", higher_ranked(&t.generic_params), path(&t.trait_)))
        .collect();
    parts.extend(d.lifetime.clone());
    format!("dyn {}", parts.join(" + "))
}

fn function_pointer(fp: &FunctionPointer) -> String {
    let mut inputs: Vec<String> = fp.sig.inputs.iter().map(|(_, t)| ty(t)).collect();
    if fp.sig.is_c_variadic {
        inputs.push("...".to_string());
    }
    let output = fp
        .sig
        .output
        .as_ref()
        .map(|o| format!(" -> {}", ty(o)))
        .unwrap_or_default();
    format!(
        "{}{}fn({}){output}",
        higher_ranked(&fp.generic_params),
        header(&fp.header),
        inputs.join(", ")
    )
}

fn generic_param(p: &GenericParamDef) -> String {
    match &p.kind {
        GenericParamDefKind::Lifetime { outlives } if outlives.is_empty() => p.name.clone(),
        GenericParamDefKind::Lifetime { outlives } => {
            format!("{}: {}", p.name, outlives.join(" + "))
        }
        GenericParamDefKind::Type {
            bounds: b, default, ..
        } => {
            let mut out = p.name.clone();
            if !b.is_empty() {
                out.push_str(&format!(": {}", bounds(b)));
            }
            if let Some(default) = default {
                out.push_str(&format!(" = {}", ty(default)));
            }
            out
        }
        GenericParamDefKind::Const { type_, default } => {
            let default = default
                .as_ref()
                .map(|d| format!(" = {d}"))
                .unwrap_or_default();
            format!("const {}: {}{default}", p.name, ty(type_))
        }
    }
}

fn where_predicate(p: &WherePredicate) -> String {
    match p {
        WherePredicate::BoundPredicate {
            type_,
            bounds: b,
            generic_params,
        } => format!(
            "{}{}: {}",
            higher_ranked(generic_params),
            ty(type_),
            bounds(b)
        ),
        WherePredicate::LifetimePredicate { lifetime, outlives } => {
            format!("{lifetime}: {}", outlives.join(" + "))
        }
        WherePredicate::EqPredicate { lhs, rhs } => format!("{} = {}", ty(lhs), term(rhs)),
    }
}

fn join(parts: impl Iterator<Item = String>) -> String {
    parts.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::name_crate;
    use crate::{
        client::{
            get_item::{Verbosity, get_item},
            list_implementors::list_implementors,
            list_impls::list_impls,
        },
        test_utils::docs_fixture,
    };
    use test_case::test_case;

    #[test_case("axum_0.8.9.json.zst", "axum::Router", "impl<S> Clone for Router<S>")]
    #[test_case(
        "anyhow_1.0.100.json.zst",
        "anyhow::Chain",
        "impl<'a> !Send for Chain<'a>"
    )]
    #[test_case(
        "anyhow_1.0.100.json.zst",
        "anyhow::Error",
        "impl<T, U> Into<U> for T where U: From<T>"
    )]
    #[test_case(
        "axum_0.8.9.json.zst",
        "axum::routing::RouterAsService",
        "impl<'a, B, S> !RefUnwindSafe for RouterAsService<'a, B, S>"
    )]
    #[tokio::test]
    async fn renders_impl_headers(fixture: &str, path: &str, expected: &str) -> anyhow::Result<()> {
        let docs = docs_fixture(fixture).await?;
        let path: Vec<&str> = path.split("::").collect();
        let impls = list_impls(&docs, &path).expect("type exists");
        let headers: Vec<&str> = impls.iter().map(|i| i.signature.as_str()).collect();
        assert!(
            headers.contains(&expected),
            "{expected} not in {headers:#?}"
        );
        Ok(())
    }

    #[test_case(
        "axum::Router",
        "pub struct Router<S = ()> {\n    /* private fields */\n}"
    )]
    #[test_case(
        "axum::extract::ws::CloseFrame",
        "pub struct CloseFrame {\n    pub code: CloseCode,\n    pub reason: Utf8Bytes,\n}"
    )]
    #[test_case("axum::extract::Path", "pub struct Path<T>(pub T);")]
    #[test_case(
        "axum::extract::ws::Message",
        "pub enum Message {\n    Text(Utf8Bytes),\n    Binary(axum::body::Bytes),\n    \
         Ping(axum::body::Bytes),\n    Pong(axum::body::Bytes),\n    Close(Option<CloseFrame>),\n}"
    )]
    #[test_case(
        "axum::handler::Handler",
        "pub trait Handler<T, S>: Clone + Send + Sync + Sized + 'static {\n    \
         type Future: Future<Output = Response> + Send + 'static;\n    \
         fn call(self, req: Request, state: S) -> Self::Future;\n    \
         fn layer<L>(self, layer: L) -> Layered<L, Self, T, S> where L: Layer<HandlerService<Self, T, S>> + Clone, L::Service: Service<Request>;\n    \
         fn with_state(self, state: S) -> HandlerService<Self, T, S>;\n}"
    )]
    #[tokio::test]
    async fn renders_declarations(path: &str, expected: &str) -> anyhow::Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let path: Vec<&str> = path.split("::").collect();
        let item = get_item(&docs, &path, Verbosity::Signature).expect("item exists");
        assert_eq!(item.signature.as_deref(), Some(expected));
        assert!(item.inner.is_none());
        Ok(())
    }

    #[test_case("axum::routing::MethodFilter::GET", "pub const GET: Self;"; "assoc const")]
    #[test_case(
        "axum::middleware::map_request::private::Sealed",
        "pub trait Sealed<B> {}";
        "empty trait"
    )]
    #[test_case(
        "axum::serve::Listener::Io",
        "type Io: AsyncRead + AsyncWrite + Unpin + Send + 'static;";
        "assoc type"
    )]
    #[test_case("axum::extract::ws::Message::Text", "Text(Utf8Bytes)"; "tuple variant")]
    #[test_case(
        "axum::extract::path::ErrorKind::ParseErrorAtIndex",
        "ParseErrorAtIndex {\n    index: usize,\n    value: String,\n    expected_type: &'static str,\n}";
        "struct variant"
    )]
    #[test_case("axum::extract::ws::CloseFrame::code", "pub code: CloseCode"; "struct field")]
    #[test_case(
        "axum::extract::path::ErrorKind::ParseErrorAtIndex::index",
        "index: usize";
        "variant field"
    )]
    #[tokio::test]
    async fn renders_members(path: &str, expected: &str) -> anyhow::Result<()> {
        renders_declarations(path, expected).await
    }

    #[tokio::test]
    async fn names_the_crate_instead_of_crate() -> anyhow::Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        assert_eq!(
            name_crate(
                &docs,
                "fn f(a: crate::A, b: Vec<crate::b::B>) -> my_crate::C".to_string()
            ),
            "fn f(a: axum::A, b: Vec<axum::b::B>) -> my_crate::C"
        );
        Ok(())
    }

    #[tokio::test]
    async fn drops_crate_placeholder_from_macro_expansions() -> anyhow::Result<()> {
        let docs = docs_fixture("axum_0.8.9.json.zst").await?;
        let methods = crate::client::list_methods::list_methods(&docs, &["axum", "Json"])
            .expect("Json exists");
        let fmt = methods
            .iter()
            .find(|m| m.name == "fmt")
            .expect("derived Debug");
        assert_eq!(
            fmt.signature,
            "fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result"
        );
        Ok(())
    }

    #[tokio::test]
    async fn renders_implementor_headers() -> anyhow::Result<()> {
        let docs_rand = docs_fixture("rand_0.9.2.json.zst").await?;
        let fill = list_implementors(&docs_rand, &["rand", "Fill"])
            .expect("Fill exists")
            .implementors;
        let headers: Vec<&str> = fill.iter().map(|i| i.signature.as_str()).collect();
        assert!(headers.contains(&"impl Fill for [bool]"), "{headers:#?}");
        let slice = fill
            .iter()
            .find(|i| i.signature == "impl Fill for [bool]")
            .unwrap();
        assert_eq!(slice.type_path, None);
        Ok(())
    }

    #[test_case(
        "axum_0.8.9.json.zst",
        "axum::Router::route",
        "fn route(self, path: &str, method_router: MethodRouter<S>) -> Self"
    )]
    #[test_case(
        "axum_0.8.9.json.zst",
        "axum::serve::Listener::accept",
        "fn accept(&mut self) -> impl Future<Output = (Self::Io, Self::Addr)> + Send"
    )]
    #[test_case(
        "axum_0.8.9.json.zst",
        "axum::serve::serve",
        "fn serve<L, M, S>(listener: L, make_service: M) -> Serve<L, M, S> where L: Listener, \
         M: for<'a> Service<IncomingStream<'a, L>, Error = std::convert::Infallible, Response = S>, \
         S: Service<axum_core::extract::Request, Response = axum_core::response::Response, \
         Error = std::convert::Infallible> + Clone + Send + 'static, S::Future: Send"
    )]
    #[test_case(
        "rand_0.9.2.json.zst",
        "rand::seq::IndexedRandom::choose_multiple_array",
        "fn choose_multiple_array<R, const N: usize>(&self, rng: &mut R) -> \
         Option<[Self::Output; N]> where Self::Output: Clone + Sized, R: Rng + ?Sized"
    )]
    #[tokio::test]
    async fn renders_function_signatures(
        fixture: &str,
        path: &str,
        expected: &str,
    ) -> anyhow::Result<()> {
        let docs = docs_fixture(fixture).await?;
        let path: Vec<&str> = path.split("::").collect();
        let item = get_item(&docs, &path, Verbosity::Signature).expect("item exists");
        assert_eq!(item.signature.as_deref(), Some(expected));
        assert!(item.inner.is_none());
        Ok(())
    }
}
