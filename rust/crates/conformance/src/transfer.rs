//! Run the public codecs for the shared, version-keyed interoperability cases.

use core::cell::Cell;
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::rc::Rc;

use partial_json_repair::{
    AzaJson, AzaJsonDocument, AzaJsonNumber, AzaJsonObject, AzaJsonPathStep,
    AzaJsonTransferFailure, AzaJsonTransferKind as Kind, AzaJsonTransferValue as Value,
    canonical_of, decode_updates, encode_updates, parse, stringify,
};

// Harness-only composition: copying each part once keeps this off the crate's internal builder.
fn list(values: Vec<AzaJsonDocument<'static>>) -> AzaJsonDocument<'static> {
    AzaJsonDocument::array(values.iter().map(AzaJsonDocument::root)).into_owned()
}
fn text(value: impl Into<String>) -> AzaJsonDocument<'static> {
    AzaJson::String(value.into().into()).into()
}
fn integer(value: usize) -> AzaJson<'static> {
    AzaJson::Number(AzaJsonNumber::Double(value as f64))
}

fn register<'a>(
    value: Value<'a>,
    seen: &mut HashMap<Value<'a>, usize>,
    queue: &mut Vec<Value<'a>>,
) -> usize {
    let identity = matches!(value.kind(), Kind::Object | Kind::Array)
        || matches!(value.as_number(), Some(AzaJsonNumber::Exact(_)));
    if identity && let Some(at) = seen.get(&value) {
        return *at;
    }
    let at = queue.len();
    if identity {
        seen.insert(value, at);
    }
    queue.push(value);
    at
}

fn observe(root: Value<'_>) -> AzaJsonDocument<'static> {
    let mut seen = HashMap::new();
    let mut queue = Vec::new();
    register(root, &mut seen, &mut queue);
    let mut result = Vec::new();
    let mut at = 0;
    while at < queue.len() {
        let value = queue[at];
        let observed = match value.kind() {
            Kind::Array | Kind::Object => {
                let mut entries = Vec::new();
                for (key, child) in value.entries() {
                    let key = match key {
                        AzaJsonPathStep::Key(key) => AzaJson::String(key.into_owned()),
                        AzaJsonPathStep::Index(index) => integer(index),
                    };
                    entries.push(list(vec![
                        key.into(),
                        integer(register(child, &mut seen, &mut queue)).into(),
                    ]));
                }
                if value.kind() == Kind::Array {
                    list(vec![
                        text("array"),
                        integer(value.len().expect("array kind")).into(),
                        list(entries),
                    ])
                } else {
                    list(vec![
                        text("object"),
                        AzaJson::Bool(value.null_prototype().expect("object kind")).into(),
                        list(entries),
                    ])
                }
            }
            Kind::Null => text(canonical_of(&AzaJson::Null)),
            Kind::Undefined => text(canonical_of(&AzaJson::Undefined)),
            Kind::Boolean => text(canonical_of(&AzaJson::Bool(
                value.as_bool().expect("Boolean kind"),
            ))),
            Kind::Number => text(canonical_of(&value.as_number().expect("number kind"))),
            Kind::String => text(canonical_of(&AzaJson::String(
                value.as_string().expect("string kind"),
            ))),
        };
        result.push(observed);
        at += 1;
    }
    list(result)
}

struct Chunks {
    values: std::vec::IntoIter<Result<Vec<u8>, String>>,
    state: Rc<Cell<(usize, bool)>>,
}
impl Iterator for Chunks {
    type Item = Result<Vec<u8>, String>;
    fn next(&mut self) -> Option<Self::Item> {
        let (pulls, closed) = self.state.get();
        self.state.set((pulls + 1, closed));
        self.values.next()
    }
}
impl Drop for Chunks {
    fn drop(&mut self) {
        let (pulls, _) = self.state.get();
        self.state.set((pulls, true));
    }
}

fn decode(request: &AzaJsonObject<'_>) -> Result<AzaJsonDocument<'static>, String> {
    let Some(AzaJson::Array(chunks)) = request.get("chunks") else {
        return Err("decode needs byte chunks".into());
    };
    let mut inputs = Vec::new();
    for chunk in chunks.iter() {
        let AzaJson::Array(bytes) = chunk else {
            return Err("a byte chunk must be an array".into());
        };
        let mut chunk = Vec::new();
        for byte in bytes.iter() {
            let AzaJson::Number(AzaJsonNumber::Double(value)) = byte else {
                return Err("a byte must be numeric".into());
            };
            let byte = value as u8;
            if f64::from(byte) != value {
                return Err("a byte is out of range".into());
            }
            chunk.push(byte);
        }
        inputs.push(Ok(chunk));
    }
    if let Some(AzaJson::String(cause)) = request.get("sourceError") {
        inputs.push(Err(cause
            .text()
            .ok_or("source error must be text")?
            .into_owned()));
    }
    let stop = request.get("stopAfter").and_then(|value| {
        if let AzaJson::Number(AzaJsonNumber::Double(value)) = value {
            Some(value as usize)
        } else {
            None
        }
    });
    let state = Rc::new(Cell::new((0, false)));
    let mut received = decode_updates(Chunks {
        values: inputs.into_iter(),
        state: state.clone(),
    });
    let mut readings = Vec::new();
    let mut snapshots = Vec::new();
    let mut failure: AzaJsonDocument<'static> = AzaJson::Null.into();
    loop {
        match received.read() {
            Some(Ok(value)) => readings.push(observe(value)),
            Some(Err(failed)) => {
                let last = failed
                    .last_update
                    .map_or_else(|| AzaJson::Null.into(), observe);
                failure = match failed.failure {
                    AzaJsonTransferFailure::Invalid { .. } => list(vec![text("invalid"), last]),
                    AzaJsonTransferFailure::Source { cause } => {
                        list(vec![text("source"), last, text(cause)])
                    }
                };
                break;
            }
            None => break,
        }
        if request.get("hold") == Some(AzaJson::Bool(true)) {
            snapshots.push((
                received.snapshot().ok_or("snapshot missing")?,
                readings.last().cloned().ok_or("reading missing")?,
            ));
        }
        for (snapshot, expected) in &snapshots {
            if observe(snapshot.value().ok_or("snapshot root missing")?) != *expected {
                return Err("a held reading changed".into());
            }
        }
        if stop == Some(readings.len()) {
            break;
        }
    }
    drop(received);
    for (snapshot, expected) in snapshots {
        if observe(snapshot.value().ok_or("snapshot root missing")?) != expected {
            return Err("a detached reading changed".into());
        }
    }
    let (pulls, released) = state.get();
    Ok(list(vec![
        list(readings),
        failure,
        integer(pulls).into(),
        AzaJson::Bool(released).into(),
    ]))
}

fn encode(request: AzaJson<'_>, null_prototype: bool) -> Result<String, String> {
    let AzaJson::Array(inputs) = request else {
        return Err("transfer inputs must be an array".into());
    };
    let mut readings = Vec::new();
    let parser = partial_json_repair::AzaJsonParser {
        null_prototype,
        ..Default::default()
    };
    for source in inputs.iter() {
        let AzaJson::String(source) = source else {
            return Err("transfer input must be source text".into());
        };
        let Some(text) = source.text() else {
            return Err("source text must contain escaped surrogate literals".into());
        };
        let recovered = parser
            .parse(text.as_ref())
            .map_err(|error| format!("source recovery failed: {error:?}"))?;
        readings.push(recovered.value.into_owned());
    }
    let mut wire = Vec::new();
    for packet in encode_updates(readings) {
        wire.extend(packet);
    }
    String::from_utf8(wire).map_err(|error| error.to_string())
}

fn run() -> Result<(), String> {
    let mut output = io::BufWriter::new(io::stdout().lock());
    for request in io::stdin().lock().lines() {
        let request = request.map_err(|error| error.to_string())?;
        let request = parse(request.as_str())
            .map_err(|error| format!("invalid transfer request: {error:?}"))?;
        let value: AzaJsonDocument<'static> = if let AzaJson::Object(request) = request.value.root()
        {
            if let Some(readings) = request.get("readings") {
                AzaJson::String(
                    encode(
                        readings,
                        request.get("nullPrototype") == Some(AzaJson::Bool(true)),
                    )?
                    .into(),
                )
                .into()
            } else {
                decode(&request)?
            }
        } else {
            AzaJson::String(encode(request.value.root(), false)?.into()).into()
        };
        let response = stringify(value.root())
            .map_err(|error| format!("response encoding failed: {error:?}"))?;
        writeln!(output, "{}", response.text).map_err(|error| error.to_string())?;
        output.flush().map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("transfer interoperability: {error}");
            ExitCode::FAILURE
        }
    }
}
