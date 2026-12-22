//! A tiny writer for Android's DEX bytecode format.
//!
//! Android can only start a screen that is a Java class. Rather than keep Java source in the
//! project, we generate those classes here. They hold no logic: a static initialiser that loads
//! the Rust library, an empty constructor, and `native` methods that Rust implements.
//!
//! Format: <https://source.android.com/docs/core/runtime/dex-format>

use sha1::{Digest, Sha1};
use std::collections::BTreeSet;

pub struct Class {
    /// Type descriptor, such as `Lorg/example/Main;`.
    pub name: &'static str,
    pub superclass: &'static str,
    pub interfaces: &'static [&'static str],
    pub natives: &'static [Native],
}

/// A `public native` method: name, parameter types, return type.
pub struct Native(pub &'static str, pub &'static [&'static str], pub &'static str);

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Proto {
    ret: &'static str,
    params: Vec<&'static str>,
}

impl Proto {
    fn new(params: &[&'static str], ret: &'static str) -> Self {
        Self { ret, params: params.to_vec() }
    }

    /// The "shorty" form: one letter per type, with every reference type written as `L`.
    fn shorty(&self) -> String {
        std::iter::once(&self.ret)
            .chain(&self.params)
            .map(|t| match t.as_bytes()[0] {
                b'[' => 'L',
                c => c as char,
            })
            .collect()
    }
}

// Field order matters: the derived `Ord` is exactly the order DEX requires for method ids.
// Descriptors are ASCII, so comparing the strings gives the same order as comparing indices.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Method {
    class: &'static str,
    name: &'static str,
    proto: Proto,
}

const ACC_PUBLIC: u32 = 0x1;
const ACC_STATIC: u32 = 0x8;
const ACC_NATIVE: u32 = 0x100;
const ACC_CONSTRUCTOR: u32 = 0x1_0000;
const NO_INDEX: u32 = u32::MAX;
const HEADER_SIZE: usize = 0x70;

/// Builds a `classes.dex` whose classes all load `library` when first used.
pub fn build(classes: &[Class], library: &'static str) -> Vec<u8> {
    let init = |class| Method { class, name: "<init>", proto: Proto::new(&[], "V") };
    let clinit = |class| Method { class, name: "<clinit>", proto: Proto::new(&[], "V") };
    let load_library = Method {
        class: "Ljava/lang/System;",
        name: "loadLibrary",
        proto: Proto::new(&["Ljava/lang/String;"], "V"),
    };
    let native = |class, n: &Native| Method { class, name: n.0, proto: Proto::new(n.1, n.2) };

    // 1. Gather every method, prototype, type and string. BTreeSet sorts and removes duplicates.
    let mut methods = BTreeSet::from([load_library.clone()]);
    let mut types = BTreeSet::new();
    for c in classes {
        methods.extend([init(c.superclass), init(c.name), clinit(c.name)]);
        methods.extend(c.natives.iter().map(|n| native(c.name, n)));
        types.extend(c.interfaces);
    }
    let protos: BTreeSet<Proto> = methods.iter().map(|m| m.proto.clone()).collect();
    types.extend(methods.iter().map(|m| m.class));
    for p in &protos {
        types.insert(p.ret);
        types.extend(&p.params);
    }
    let mut strings: BTreeSet<String> = types.iter().map(|t| t.to_string()).collect();
    strings.extend(methods.iter().map(|m| m.name.to_string()));
    strings.extend(protos.iter().map(Proto::shorty));
    strings.insert(library.to_string());

    let methods = Vec::from_iter(methods);
    let protos = Vec::from_iter(protos);
    let types = Vec::from_iter(types);
    let strings = Vec::from_iter(strings);
    let string_idx = |s: &str| index(&strings, |x| x.as_str().cmp(s));
    let type_idx = |t: &str| index(&types, |x| (**x).cmp(t));
    let method_idx = |m: &Method| index(&methods, |x| x.cmp(m));

    // 2. The tables have fixed-size rows, so every offset is known before writing.
    let string_ids = HEADER_SIZE;
    let type_ids = string_ids + 4 * strings.len();
    let proto_ids = type_ids + 4 * types.len();
    let method_ids = proto_ids + 12 * protos.len();
    let class_defs = method_ids + 8 * methods.len();
    let data = class_defs + 32 * classes.len();

    // 3. The data section, in one contiguous run per kind of item.
    let mut out = vec![0; data];

    let type_lists = out.len();
    let mut type_list_count = 0;
    let mut type_list = |out: &mut Vec<u8>, list: &[&str]| -> u32 {
        if list.is_empty() {
            return 0;
        }
        align4(out);
        type_list_count += 1;
        let offset = out.len() as u32;
        push_u32(out, list.len() as u32);
        for t in list {
            push_u16(out, type_idx(t) as u16);
        }
        offset
    };
    let proto_params: Vec<u32> = protos.iter().map(|p| type_list(&mut out, &p.params)).collect();
    let class_interfaces: Vec<u32> = classes.iter().map(|c| type_list(&mut out, c.interfaces)).collect();

    align4(&mut out);
    let code_items = out.len();
    let mut code = |ins: u16, instructions: &[u16]| -> u32 {
        align4(&mut out);
        let offset = out.len() as u32;
        // One register, `ins` of it a parameter, one outgoing argument, no try blocks.
        for v in [1, ins, 1, 0] {
            push_u16(&mut out, v);
        }
        push_u32(&mut out, 0); // no debug info
        push_u32(&mut out, instructions.len() as u32);
        for &i in instructions {
            push_u16(&mut out, i);
        }
        offset
    };
    const RETURN_VOID: u16 = 0x000e;
    let bodies: Vec<(u32, u32)> = classes
        .iter()
        .map(|c| {
            let clinit = code(
                0,
                &[
                    0x001a, // const-string v0, library
                    string_idx(library) as u16,
                    0x1071, // invoke-static {v0}, System.loadLibrary
                    method_idx(&load_library) as u16,
                    0,
                    RETURN_VOID,
                ],
            );
            let init = code(
                1,
                &[
                    0x1070, // invoke-direct {v0}, super.<init>
                    method_idx(&init(c.superclass)) as u16,
                    0,
                    RETURN_VOID,
                ],
            );
            (clinit, init)
        })
        .collect();

    let string_data = out.len();
    let string_offsets: Vec<u32> = strings
        .iter()
        .map(|s| {
            assert!(s.is_ascii(), "only ASCII names are supported");
            let offset = out.len() as u32;
            push_uleb(&mut out, s.len() as u32);
            out.extend(s.as_bytes());
            out.push(0);
            offset
        })
        .collect();

    let class_data = out.len();
    let class_data_offsets: Vec<u32> = classes
        .iter()
        .zip(&bodies)
        .map(|(c, &(clinit_code, init_code))| {
            let offset = out.len() as u32;
            // Counts: static fields, instance fields, direct methods, virtual methods.
            for n in [0, 0, 2, c.natives.len() as u32] {
                push_uleb(&mut out, n);
            }
            // `<clinit>` sorts before `<init>`, as the format needs ascending indices.
            let direct = [
                (method_idx(&clinit(c.name)), ACC_STATIC | ACC_CONSTRUCTOR, clinit_code),
                (method_idx(&init(c.name)), ACC_PUBLIC | ACC_CONSTRUCTOR, init_code),
            ];
            let mut virtuals: Vec<_> = c
                .natives
                .iter()
                .map(|n| (method_idx(&native(c.name, n)), ACC_PUBLIC | ACC_NATIVE, 0))
                .collect();
            virtuals.sort_unstable();
            for group in [&direct[..], &virtuals[..]] {
                let mut previous = 0;
                for &(idx, flags, code) in group {
                    push_uleb(&mut out, idx - previous);
                    push_uleb(&mut out, flags);
                    push_uleb(&mut out, code);
                    previous = idx;
                }
            }
            offset
        })
        .collect();

    align4(&mut out);
    let map = out.len();
    let sections = [
        (0x0000, 1, 0),
        (0x0001, strings.len(), string_ids),
        (0x0002, types.len(), type_ids),
        (0x0003, protos.len(), proto_ids),
        (0x0005, methods.len(), method_ids),
        (0x0006, classes.len(), class_defs),
        (0x1001, type_list_count, type_lists),
        (0x2001, bodies.len() * 2, code_items),
        (0x2002, strings.len(), string_data),
        (0x2000, classes.len(), class_data),
        (0x1000, 1, map),
    ];
    push_u32(&mut out, sections.len() as u32);
    for (kind, count, offset) in sections {
        push_u32(&mut out, kind);
        push_u32(&mut out, count as u32);
        push_u32(&mut out, offset as u32);
    }

    // 4. Now that all data offsets are known, write the tables and the header.
    let mut tables = Vec::with_capacity(data - HEADER_SIZE);
    for offset in string_offsets {
        push_u32(&mut tables, offset);
    }
    for t in &types {
        push_u32(&mut tables, string_idx(t));
    }
    for (p, params) in protos.iter().zip(proto_params) {
        push_u32(&mut tables, string_idx(&p.shorty()));
        push_u32(&mut tables, type_idx(p.ret));
        push_u32(&mut tables, params);
    }
    for m in &methods {
        push_u16(&mut tables, type_idx(m.class) as u16);
        push_u16(&mut tables, index(&protos, |p| p.cmp(&m.proto)) as u16);
        push_u32(&mut tables, string_idx(m.name));
    }
    for (i, c) in classes.iter().enumerate() {
        for v in [
            type_idx(c.name),
            ACC_PUBLIC,
            type_idx(c.superclass),
            class_interfaces[i],
            NO_INDEX, // source file
            0,        // annotations
            class_data_offsets[i],
            0, // static values
        ] {
            push_u32(&mut tables, v);
        }
    }
    out[HEADER_SIZE..data].copy_from_slice(&tables);

    let mut header = Vec::with_capacity(HEADER_SIZE);
    header.extend(b"dex\n035\0");
    header.extend([0; 24]); // checksum and signature, filled in below
    for v in [
        out.len(),
        HEADER_SIZE,
        0x1234_5678, // byte order marker
        0,
        0, // link section
        map,
        strings.len(),
        string_ids,
        types.len(),
        type_ids,
        protos.len(),
        proto_ids,
        0,
        0, // fields
        methods.len(),
        method_ids,
        classes.len(),
        class_defs,
        out.len() - data,
        data,
    ] {
        push_u32(&mut header, v as u32);
    }
    out[..HEADER_SIZE].copy_from_slice(&header);

    // The checksum covers the signature, so the signature has to be written first.
    let signature = Sha1::digest(&out[32..]);
    out[12..32].copy_from_slice(&signature);
    let checksum = adler32(&out[12..]);
    out[8..12].copy_from_slice(&checksum.to_le_bytes());
    out
}

fn index<T>(sorted: &[T], compare: impl FnMut(&T) -> std::cmp::Ordering) -> u32 {
    sorted.binary_search_by(compare).expect("every referenced item was gathered in step 1") as u32
}

fn align4(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend(v.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_le_bytes());
}

/// Unsigned LEB128: seven bits per byte, with the top bit meaning "more follows".
fn push_uleb(out: &mut Vec<u8>, mut v: u32) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn adler32(bytes: &[u8]) -> u32 {
    let (a, b) = bytes.iter().fold((1u32, 0u32), |(a, b), &byte| {
        let a = (a + u32::from(byte)) % 65521;
        (a, (b + a) % 65521)
    });
    b << 16 | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings() {
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        let mut out = Vec::new();
        push_uleb(&mut out, 624_485);
        assert_eq!(out, [0xe5, 0x8e, 0x26]);
        assert_eq!(Proto::new(&["I", "[B", "La;"], "V").shorty(), "VILL");
    }
}
