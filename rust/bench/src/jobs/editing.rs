//! Changing a parsed value and building one: the six cases of sonic-rs's `value_operator` benchmark
//! (`benchmarks/benches/value_operator.rs`, read 2026-12-25), and writing a document with its keys
//! in order. One trait names the steps, so every library does the same ones in the same order.

use std::cell::RefCell;
use std::hint::black_box;

use partial_json_repair::{AzaJsonDocument, AzaJsonEditable};
use serde_json::json;
use sonic_rs::{JsonContainerTrait as _, JsonValueMutTrait as _, JsonValueTrait as _};

use super::Held;

const PUSHED: i64 = 100;
const CHANGES: i64 = 10;
const OUTER: usize = 100;
const INNER: usize = 1000;

/// A library whose values can be read, changed and written.
pub trait Library: 'static {
    /// The value as parsed or finished: what a caller reads and keeps.
    type Kept: Clone + 'static;
    /// The value while it changes.
    type Open: Clone + 'static;

    fn read(json: &'static mut [u8]) -> Option<Self::Kept>;
    fn open(value: Self::Kept) -> Self::Open;
    fn finish(value: Self::Open) -> Self::Kept;
    fn array() -> Self::Open;
    fn object() -> Self::Open;
    fn push(array: &mut Self::Open, item: i64);
    fn insert_number(object: &mut Self::Open, key: &str, value: i64);
    fn insert_true(object: &mut Self::Open, key: &str);
    fn insert(object: &mut Self::Open, key: &str, value: Self::Open);
    fn member<'a>(object: &'a mut Self::Open, key: &str) -> &'a mut Self::Open;
    /// Length of `statuses[4].entities.media[0].source_status_id_str`, 0 when it is not found.
    fn status_id(value: &Self::Kept) -> usize;
    fn has(object: &Self::Kept, key: &str) -> bool;
    /// The number under `id` of an item, found by its place.
    fn id_at(list: &Self::Kept, nth: usize) -> Option<f64>;
    /// The number under `id` of a member, found by its key.
    fn id_of(object: &Self::Kept, key: &str) -> Option<f64>;
    fn text(value: &Self::Kept) -> String;
}

pub struct Ours;
impl Library for Ours {
    type Kept = AzaJsonDocument<'static>;
    type Open = AzaJsonEditable<'static>;

    fn read(json: &'static mut [u8]) -> Option<Self::Kept> {
        crate::OPTIONS.parse(&*json).ok().map(|read| read.value)
    }
    fn open(value: Self::Kept) -> Self::Open {
        value.into()
    }
    fn finish(value: Self::Open) -> Self::Kept {
        value.into_document()
    }
    fn array() -> Self::Open {
        AzaJsonEditable::array()
    }
    fn object() -> Self::Open {
        AzaJsonEditable::object()
    }
    fn push(array: &mut Self::Open, item: i64) {
        array.push(item).expect("an array");
    }
    fn insert_number(object: &mut Self::Open, key: &str, value: i64) {
        object.insert(key.to_owned(), value);
    }
    fn insert_true(object: &mut Self::Open, key: &str) {
        object.insert(key.to_owned(), true);
    }
    fn insert(object: &mut Self::Open, key: &str, value: Self::Open) {
        object.insert(key.to_owned(), value);
    }
    fn member<'a>(object: &'a mut Self::Open, key: &str) -> &'a mut Self::Open {
        object.member_mut(key).expect("a member just inserted")
    }
    fn status_id(value: &Self::Kept) -> usize {
        let media = (value.get("statuses"))
            .and_then(|statuses| statuses.item(4)?.get("entities")?.get("media")?.item(0));
        media
            .and_then(|media| media.get("source_status_id_str")?.text())
            .map_or(0, str::len)
    }
    fn has(object: &Self::Kept, key: &str) -> bool {
        object.get(key).is_some()
    }
    fn id_at(list: &Self::Kept, nth: usize) -> Option<f64> {
        list.item(nth)?.get("id")?.number()
    }
    fn id_of(object: &Self::Kept, key: &str) -> Option<f64> {
        object.get(key)?.get("id")?.number()
    }
    fn text(value: &Self::Kept) -> String {
        partial_json_repair::to_string(&value.root()).expect("a finite tree")
    }
}

pub struct Sonic;
impl Library for Sonic {
    type Kept = sonic_rs::Value;
    type Open = sonic_rs::Value;

    fn read(json: &'static mut [u8]) -> Option<Self::Kept> {
        sonic_rs::from_slice(json).ok()
    }
    fn open(value: Self::Kept) -> Self::Open {
        value
    }
    fn finish(value: Self::Open) -> Self::Kept {
        value
    }
    fn array() -> Self::Open {
        sonic_rs::Array::new().into()
    }
    fn object() -> Self::Open {
        sonic_rs::Object::new().into()
    }
    fn push(array: &mut Self::Open, item: i64) {
        array.as_array_mut().expect("an array").push(item);
    }
    fn insert_number(object: &mut Self::Open, key: &str, value: i64) {
        object
            .as_object_mut()
            .expect("an object")
            .insert(key, value);
    }
    fn insert_true(object: &mut Self::Open, key: &str) {
        object.as_object_mut().expect("an object").insert(key, true);
    }
    fn insert(object: &mut Self::Open, key: &str, value: Self::Open) {
        object
            .as_object_mut()
            .expect("an object")
            .insert(key, value);
    }
    fn member<'a>(object: &'a mut Self::Open, key: &str) -> &'a mut Self::Open {
        object.get_mut(key).expect("a member just inserted")
    }
    fn status_id(value: &Self::Kept) -> usize {
        value["statuses"][4]["entities"]["media"][0]["source_status_id_str"]
            .as_str()
            .map_or(0, str::len)
    }
    fn has(object: &Self::Kept, key: &str) -> bool {
        object
            .as_object()
            .is_some_and(|object| object.get(&key).is_some())
    }
    fn id_at(list: &Self::Kept, nth: usize) -> Option<f64> {
        list.get(nth)?.get("id")?.as_f64()
    }
    fn id_of(object: &Self::Kept, key: &str) -> Option<f64> {
        object.get(key)?.get("id")?.as_f64()
    }
    fn text(value: &Self::Kept) -> String {
        sonic_rs::to_string(value).expect("a finite tree")
    }
}

pub struct Serde;
impl Library for Serde {
    type Kept = serde_json::Value;
    type Open = serde_json::Value;

    fn read(json: &'static mut [u8]) -> Option<Self::Kept> {
        serde_json::from_slice(json).ok()
    }
    fn open(value: Self::Kept) -> Self::Open {
        value
    }
    fn finish(value: Self::Open) -> Self::Kept {
        value
    }
    fn array() -> Self::Open {
        serde_json::Value::Array(Vec::new())
    }
    fn object() -> Self::Open {
        serde_json::Value::Object(serde_json::Map::new())
    }
    fn push(array: &mut Self::Open, item: i64) {
        array.as_array_mut().expect("an array").push(item.into());
    }
    fn insert_number(object: &mut Self::Open, key: &str, value: i64) {
        Self::insert(object, key, value.into());
    }
    fn insert_true(object: &mut Self::Open, key: &str) {
        Self::insert(object, key, true.into());
    }
    fn insert(object: &mut Self::Open, key: &str, value: Self::Open) {
        object
            .as_object_mut()
            .expect("an object")
            .insert(key.to_owned(), value);
    }
    fn member<'a>(object: &'a mut Self::Open, key: &str) -> &'a mut Self::Open {
        object.get_mut(key).expect("a member just inserted")
    }
    fn status_id(value: &Self::Kept) -> usize {
        value["statuses"][4]["entities"]["media"][0]["source_status_id_str"]
            .as_str()
            .map_or(0, str::len)
    }
    fn has(object: &Self::Kept, key: &str) -> bool {
        object.get(key).is_some()
    }
    fn id_at(list: &Self::Kept, nth: usize) -> Option<f64> {
        list.get(nth)?.get("id")?.as_f64()
    }
    fn id_of(object: &Self::Kept, key: &str) -> Option<f64> {
        object.get(key)?.get("id")?.as_f64()
    }
    fn text(value: &Self::Kept) -> String {
        serde_json::to_string(value).expect("a finite tree")
    }
}

pub struct Simd;
impl Library for Simd {
    type Kept = simd_json::OwnedValue;
    type Open = simd_json::OwnedValue;

    fn read(json: &'static mut [u8]) -> Option<Self::Kept> {
        simd_json::to_owned_value(json).ok()
    }
    fn open(value: Self::Kept) -> Self::Open {
        value
    }
    fn finish(value: Self::Open) -> Self::Kept {
        value
    }
    fn array() -> Self::Open {
        simd_json::OwnedValue::Array(Box::default())
    }
    fn object() -> Self::Open {
        simd_json::OwnedValue::Object(Box::default())
    }
    fn push(array: &mut Self::Open, item: i64) {
        let simd_json::OwnedValue::Array(items) = array else {
            panic!("an array")
        };
        items.push(item.into());
    }
    fn insert_number(object: &mut Self::Open, key: &str, value: i64) {
        Self::insert(object, key, value.into());
    }
    fn insert_true(object: &mut Self::Open, key: &str) {
        Self::insert(object, key, true.into());
    }
    fn insert(object: &mut Self::Open, key: &str, value: Self::Open) {
        let simd_json::OwnedValue::Object(members) = object else {
            panic!("an object")
        };
        members.insert(key.to_owned(), value);
    }
    fn member<'a>(object: &'a mut Self::Open, key: &str) -> &'a mut Self::Open {
        let simd_json::OwnedValue::Object(members) = object else {
            panic!("an object")
        };
        members.get_mut(key).expect("a member just inserted")
    }
    fn status_id(value: &Self::Kept) -> usize {
        match &value["statuses"][4]["entities"]["media"][0]["source_status_id_str"] {
            simd_json::OwnedValue::String(id) => id.len(),
            _ => 0,
        }
    }
    fn has(object: &Self::Kept, key: &str) -> bool {
        matches!(object, simd_json::OwnedValue::Object(members) if members.contains_key(key))
    }
    fn id_at(list: &Self::Kept, nth: usize) -> Option<f64> {
        use simd_json::prelude::*;
        list.get_idx(nth)?.get("id")?.cast_f64()
    }
    fn id_of(object: &Self::Kept, key: &str) -> Option<f64> {
        use simd_json::prelude::*;
        object.get(key)?.get("id")?.cast_f64()
    }
    fn text(value: &Self::Kept) -> String {
        simd_json::to_string(value).expect("a finite tree")
    }
}

/// Runs `job` on the case's value, read once before the counted calls.
fn on_kept<L: Library>(
    slot: &'static std::thread::LocalKey<Held<L::Kept>>,
    input: &[u8],
    build: fn(&[u8]) -> Option<L::Kept>,
    job: fn(&L::Kept) -> usize,
) -> usize {
    let key = (input.as_ptr() as usize, input.len());
    slot.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_none_or(|held| (held.0, held.1) != key) {
            *slot = build(input).map(|value| (key.0, key.1, value));
        }
        slot.as_ref().map_or(0, |(_, _, value)| job(value))
    })
}

fn read<L: Library>(input: &[u8]) -> Option<L::Kept> {
    L::read(Box::leak(input.to_vec().into_boxed_slice()))
}

fn pushed<L: Library>() -> L::Open {
    let mut array = L::array();
    for item in 0..PUSHED {
        L::push(&mut array, black_box(item));
    }
    array
}

/// Sets a root member and keeps a copy, ten times: a caller saving a version per change.
fn changed<L: Library>(value: &L::Kept) -> L::Open {
    let mut value = L::open(value.clone());
    for change in 0..CHANGES {
        L::insert_number(&mut value, "inserted", change);
        black_box(value.clone());
    }
    value
}

fn built<L: Library>(outer: usize, inner: usize) -> L::Open {
    let mut all = L::object();
    for at in 0..outer {
        let mut one = L::object();
        for (parent, key) in [
            (&[][..], "a"),
            (&["a"], "b"),
            (&["a", "b"], "c"),
            (&["a", "b", "c"], "d"),
        ] {
            L::insert(
                parent.iter().fold(&mut one, |at, key| L::member(at, key)),
                key,
                L::object(),
            );
        }
        let deepest = ["a", "b", "c", "d"]
            .iter()
            .fold(&mut one, |at, key| L::member(at, key));
        for key in 0..inner {
            L::insert_true(deepest, &key.to_string());
        }
        L::insert(&mut all, &at.to_string(), one);
    }
    all
}

/// Records a caller reads one by one, by place or by name.
const RECORDS: usize = 10_000;

fn record(nth: usize) -> String {
    format!(r#"{{"id":{nth},"name":"user {nth}","tags":["a","b"]}}"#)
}
fn list_text() -> String {
    let records: Vec<_> = (0..RECORDS).map(record).collect();
    format!("[{}]", records.join(","))
}
fn names() -> &'static [String] {
    static NAMES: std::sync::LazyLock<Vec<String>> =
        std::sync::LazyLock::new(|| (0..RECORDS).map(|nth| format!("user-{nth}")).collect());
    &NAMES
}
fn object_text() -> String {
    let named = names().iter().enumerate();
    let records: Vec<_> = named
        .map(|(nth, name)| format!("{name:?}:{}", record(nth)))
        .collect();
    format!("{{{}}}", records.join(","))
}
/// How many of the ids that `id` finds are the ones asked for.
fn right_ids(id: impl Fn(usize) -> Option<f64>) -> usize {
    (0..RECORDS)
        .filter(|&nth| id(black_box(nth)) == Some(nth as f64))
        .count()
}

macro_rules! jobs {
    ($library:ty, $get:ident, $push:ident, $clone:ident, $change:ident, $build:ident, $look_up:ident, $items:ident, $members:ident) => {
        pub fn $get(input: &[u8]) -> usize {
            thread_local!(static KEPT: Held<<$library as Library>::Kept> = const { RefCell::new(None) });
            on_kept::<$library>(&KEPT, input, read::<$library>, <$library>::status_id)
        }
        pub fn $push(_: &[u8]) -> usize {
            black_box(pushed::<$library>());
            PUSHED as usize
        }
        pub fn $clone(input: &[u8]) -> usize {
            thread_local!(static KEPT: Held<<$library as Library>::Kept> = const { RefCell::new(None) });
            on_kept::<$library>(&KEPT, input, read::<$library>, |value| {
                black_box(value.clone());
                1
            })
        }
        pub fn $change(input: &[u8]) -> usize {
            thread_local!(static KEPT: Held<<$library as Library>::Kept> = const { RefCell::new(None) });
            on_kept::<$library>(&KEPT, input, read::<$library>, |value| {
                black_box(changed::<$library>(value));
                CHANGES as usize
            })
        }
        pub fn $build(_: &[u8]) -> usize {
            black_box(built::<$library>(OUTER, INNER));
            OUTER * INNER
        }
        pub fn $items(input: &[u8]) -> usize {
            thread_local!(static KEPT: Held<<$library as Library>::Kept> = const { RefCell::new(None) });
            on_kept::<$library>(
                &KEPT,
                input,
                |_| read::<$library>(list_text().as_bytes()),
                |list| right_ids(|nth| <$library>::id_at(list, nth)),
            )
        }
        pub fn $members(input: &[u8]) -> usize {
            thread_local!(static KEPT: Held<<$library as Library>::Kept> = const { RefCell::new(None) });
            on_kept::<$library>(
                &KEPT,
                input,
                |_| read::<$library>(object_text().as_bytes()),
                |object| right_ids(|nth| <$library>::id_of(object, &names()[nth])),
            )
        }
        pub fn $look_up(input: &[u8]) -> usize {
            thread_local!(static KEPT: Held<<$library as Library>::Kept> = const { RefCell::new(None) });
            on_kept::<$library>(
                &KEPT,
                input,
                |_| Some(<$library>::finish(built::<$library>(OUTER, 1))),
                |value| {
                    let mut found = 0;
                    for _ in 0..OUTER {
                        for key in 0..OUTER {
                            found += usize::from(<$library>::has(value, &key.to_string()));
                        }
                    }
                    found
                },
            )
        }
    };
}
jobs!(
    Ours, get, push, clone, change, build, look_up, items, members
);
jobs!(
    Sonic,
    get_sonic,
    push_sonic,
    clone_sonic,
    change_sonic,
    build_sonic,
    look_up_sonic,
    items_sonic,
    members_sonic
);
jobs!(
    Serde,
    get_serde,
    push_serde,
    clone_serde,
    change_serde,
    build_serde,
    look_up_serde,
    items_serde,
    members_serde
);
jobs!(
    Simd,
    get_simd,
    push_simd,
    clone_simd,
    change_simd,
    build_simd,
    look_up_simd,
    items_simd,
    members_simd
);

/// The value one job leaves, as JSON, beside the value it must leave.
fn answer_of<L: Library>(job: &str, input: &[u8]) -> Option<(String, String)> {
    let source = || serde_json::from_slice::<serde_json::Value>(input).ok();
    let text = |value: L::Open| L::text(&L::finish(value));
    Some(match job {
        "edit-read" => {
            let id = &source()?["statuses"][4]["entities"]["media"][0]["source_status_id_str"];
            (
                json!(L::status_id(&read::<L>(input)?)).to_string(),
                json!(id.as_str()?.len()).to_string(),
            )
        }
        "edit-push" => (
            text(pushed::<L>()),
            json!((0..PUSHED).collect::<Vec<_>>()).to_string(),
        ),
        "edit-clone" => (L::text(&read::<L>(input)?.clone()), source()?.to_string()),
        "edit-change" => {
            let mut expected = source()?;
            expected["inserted"] = json!(CHANGES - 1);
            (text(changed::<L>(&read::<L>(input)?)), expected.to_string())
        }
        "edit-build" | "edit-look-up" => {
            let inner = if job == "edit-build" { INNER } else { 1 };
            let named = |many: usize, value: serde_json::Value| {
                serde_json::Value::Object(
                    (0..many)
                        .map(|key| (key.to_string(), value.clone()))
                        .collect(),
                )
            };
            let one = json!({"a":{"b":{"c":{"d": named(inner, json!(true))}}}});
            (
                text(built::<L>(OUTER, inner)),
                named(OUTER, one).to_string(),
            )
        }
        // The job itself compares each id with the one it asked for.
        "edit-items" | "edit-members" => {
            let text = if job == "edit-items" {
                list_text()
            } else {
                object_text()
            };
            let value = read::<L>(text.as_bytes())?;
            let found = right_ids(|nth| match job {
                "edit-items" => L::id_at(&value, nth),
                _ => L::id_of(&value, &names()[nth]),
            });
            (found.to_string(), RECORDS.to_string())
        }
        _ => return None,
    })
}

pub(crate) fn answer(subject: &str, input: &[u8]) -> Option<(String, String)> {
    let (library, job) = subject.split_once("-edit-")?;
    let job = format!("edit-{job}");
    match library {
        "ours" => answer_of::<Ours>(&job, input),
        "sonic-rs" => answer_of::<Sonic>(&job, input),
        "serde_json" => answer_of::<Serde>(&job, input),
        "simd-json" => answer_of::<Simd>(&job, input),
        _ => None,
    }
}

/// Parse, order the members of every object by key, write: text two callers can compare or hash.
/// The rivals read into `serde_json::Value`, whose map is ordered by key in this build.
pub fn sorted_text(input: &[u8]) -> Option<String> {
    let value = crate::WRITE_OPTIONS.parse(input).ok()?.value;
    partial_json_repair::to_string(&value.with_sorted_keys().root()).ok()
}
pub fn write_sorted(input: &[u8]) -> usize {
    sorted_text(input).map_or(0, |text| text.len())
}
pub fn write_sorted_serde(input: &[u8]) -> usize {
    serde_json::from_slice::<serde_json::Value>(input)
        .ok()
        .and_then(|value| serde_json::to_string(&value).ok())
        .map_or(0, |text| text.len())
}
pub fn write_sorted_sonic(input: &[u8]) -> usize {
    sonic_rs::from_slice::<serde_json::Value>(input)
        .ok()
        .and_then(|value| sonic_rs::to_string(&value).ok())
        .map_or(0, |text| text.len())
}
pub fn write_sorted_simd(input: &[u8]) -> usize {
    simd_json::from_slice::<serde_json::Value>(&mut input.to_vec())
        .ok()
        .and_then(|value| simd_json::to_string(&value).ok())
        .map_or(0, |text| text.len())
}
pub fn write_sorted_struson(input: &[u8]) -> usize {
    super::write_back_struson(input)
}
