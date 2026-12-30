//! Zero-dependency declarative macro tying each Rust serde DTO struct directly
//! to its `TsDecl::Interface` schema definition.

/// Declares a canonical serde DTO struct and its matching `TsDecl::Interface` in one place.
#[macro_export]
macro_rules! dto_struct {
    (
        $(#[$meta:meta])*
        pub struct $name:ident ($doc:literal) {
            $($body:tt)*
        }
    ) => {
        $crate::__dto_struct_parse!(
            meta: [$(#[$meta])*],
            name: $name,
            doc: $doc,
            struct_fields: [],
            ts_fields: [],
            rest: [$($body)*]
        );
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __dto_struct_parse {
    (
        meta: [$(#[$meta:meta])*],
        name: $name:ident,
        doc: $doc:literal,
        struct_fields: [$($sf:tt)*],
        ts_fields: [$($tf:tt)*],
        rest: []
    ) => {
        #[doc = $doc]
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
        pub struct $name {
            $($sf)*
        }

        impl $name {
            pub const fn ts_decl() -> $crate::ts_emit::TsDecl {
                const FIELDS: &[$crate::ts_emit::TsField] = &[$($tf)*];
                $crate::ts_emit::TsDecl::Interface { name: stringify!($name), doc: $doc, fields: FIELDS }
            }
        }
    };
    (
        meta: [$($meta:tt)*], name: $name:ident, doc: $doc:literal,
        struct_fields: [$($sf:tt)*], ts_fields: [$($tf:tt)*],
        rest: [$f:ident as $w:literal ? : $rty:ty => $tsty:literal $(, $($tail:tt)*)?]
    ) => {
        $crate::__dto_struct_parse!(
            meta: [$($meta)*], name: $name, doc: $doc,
            struct_fields: [$($sf)* #[serde(rename = $w, default, skip_serializing_if = "Option::is_none")] pub $f: Option<$rty>,],
            ts_fields: [$($tf)* $crate::ts_emit::TsField::opt($w, $tsty),],
            rest: [$($($tail)*)?]
        );
    };
    (
        meta: [$($meta:tt)*], name: $name:ident, doc: $doc:literal,
        struct_fields: [$($sf:tt)*], ts_fields: [$($tf:tt)*],
        rest: [$f:ident as $w:literal : $rty:ty => $tsty:literal $(, $($tail:tt)*)?]
    ) => {
        $crate::__dto_struct_parse!(
            meta: [$($meta)*], name: $name, doc: $doc,
            struct_fields: [$($sf)* #[serde(rename = $w)] pub $f: $rty,],
            ts_fields: [$($tf)* $crate::ts_emit::TsField::req($w, $tsty),],
            rest: [$($($tail)*)?]
        );
    };
    (
        meta: [$($meta:tt)*], name: $name:ident, doc: $doc:literal,
        struct_fields: [$($sf:tt)*], ts_fields: [$($tf:tt)*],
        rest: [$f:ident ? : $rty:ty => $tsty:literal $(, $($tail:tt)*)?]
    ) => {
        $crate::__dto_struct_parse!(
            meta: [$($meta)*], name: $name, doc: $doc,
            struct_fields: [$($sf)* #[serde(default, skip_serializing_if = "Option::is_none")] pub $f: Option<$rty>,],
            ts_fields: [$($tf)* $crate::ts_emit::TsField::opt(stringify!($f), $tsty),],
            rest: [$($($tail)*)?]
        );
    };
    (
        meta: [$($meta:tt)*], name: $name:ident, doc: $doc:literal,
        struct_fields: [$($sf:tt)*], ts_fields: [$($tf:tt)*],
        rest: [$f:ident : $rty:ty => $tsty:literal $(, $($tail:tt)*)?]
    ) => {
        $crate::__dto_struct_parse!(
            meta: [$($meta)*], name: $name, doc: $doc,
            struct_fields: [$($sf)* pub $f: $rty,],
            ts_fields: [$($tf)* $crate::ts_emit::TsField::req(stringify!($f), $tsty),],
            rest: [$($($tail)*)?]
        );
    };
}
