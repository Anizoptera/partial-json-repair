// SPDX-License-Identifier: Apache-2.0
//
// The C and C++ clean-parse subjects (yyjson, RapidJSON, simdjson) as one runner in the
// `baseline.ts` matrix. Built by `native.ts` from sources pinned by commit; never an npm binding,
// whose JS boundary would be measured instead of the parser.
//
// Reads `{cases: {case: document}, wants: {case: value}}` on stdin (the same bytes every runner
// gets) and prints the `Emitted` wire format for `clean`, `jsonc` (yyjson and RapidJSON through
// their comment and trailing-comma flags) and `jsonl` (one record per call; simdjson through
// `parse_many`). Each library builds a full DOM, the job the other rows do; On-Demand walks every
// value, since it parses nothing it is not asked for. A rate is printed only for a reader whose
// answer equals the expected value, both written through yyjson so number spelling cannot differ:
// a parser that stopped early, dropped a record or kept a comment fails that comparison.
//
// The estimator transliterates `bench/estimator.ts`: calibrate a batch to 0.5 ms, warm up by at
// least 100 calls within half the 200 ms budget, then keep the minimum batch until 25 batches pass
// unbeaten. MEASUREMENT.md owns the reasons; change both together.

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <iterator>
#include <map>
#include <string>
#include <vector>

#include "yyjson.h"
#include "rapidjson/document.h"
#include "rapidjson/error/en.h"
#include "rapidjson/stringbuffer.h"
#include "rapidjson/writer.h"
#include "simdjson.h"

namespace {

using clock_type = std::chrono::steady_clock;

double now_ms() {
  return std::chrono::duration<double, std::milli>(clock_type::now().time_since_epoch()).count();
}

// Read by every subject so the optimiser cannot discard a parse.
volatile size_t sink = 0;

template <typename F> double estimate_ns(F &&fn) {
  const double min_batch_ms = 0.5;
  const int patience = 25, max_batches = 200;
  const double budget_ms = 200;
  size_t k = 1;
  for (;;) {
    double t0 = now_ms();
    for (size_t i = 0; i < k; i++) fn();
    double ms = now_ms() - t0;
    if (ms >= min_batch_ms) break;
    // A zero reading is under one clock step: double rather than aim from an invented reading.
    size_t aim =
        ms == 0 ? 0 : static_cast<size_t>((k * min_batch_ms) / (ms > 0.01 ? ms : 0.01)) + 1;
    k = k * 2 > aim ? k * 2 : aim;
  }
  double start = now_ms();
  double warm_until = start + budget_ms / 2;
  size_t warm = k > 100 ? k : 100;
  for (size_t i = 0; i < warm && now_ms() < warm_until; i++) fn();
  double deadline = start + budget_ms;
  double best = 1e300;
  int unbeaten = 0;
  for (int b = 0; b < max_batches; b++) {
    double t0 = now_ms();
    for (size_t i = 0; i < k; i++) fn();
    double ms = now_ms() - t0;
    if (ms < best) {
      best = ms;
      unbeaten = 0;
    } else if (++unbeaten >= patience) break;
    if (now_ms() > deadline) break;
  }
  return best * 1e6 / static_cast<double>(k);
}

// Every answer is compared in yyjson's spelling: one writer for both sides of the comparison.
std::string canonical(const std::string &json) {
  yyjson_doc *doc = yyjson_read(json.data(), json.size(), 0);
  if (doc == nullptr) return "";
  size_t len = 0;
  char *out = yyjson_write(doc, 0, &len);
  std::string s = out ? std::string(out, len) : "";
  std::free(out);
  yyjson_doc_free(doc);
  return s;
}

// A JSON string literal holding `text`, for an observation the runner emits inside its JSON line.
std::string quoted(const std::string &text) {
  std::string out = "\"";
  for (unsigned char c : text) {
    if (c == '"' || c == '\\') out += '\\', out += static_cast<char>(c);
    else if (c < 0x20) out += ' ';
    else out += static_cast<char>(c);
  }
  return out + "\"";
}

// Where a different answer first departs from the expected one, both respelled by `canonical`:
// this runner holds the answer as JSON text, so it names the first differing text with a little
// context on each side, where the JS runners name a value path (same-value.ts `seenDifference`).
// A slice of `text` that never splits a UTF-8 sequence: the slice is emitted inside JSON, and half a
// character would print as a replacement mark in the hover.
std::string window(const std::string &text, size_t from, size_t count) {
  auto inside = [&](size_t i) {
    return i < text.size() && (static_cast<unsigned char>(text[i]) & 0xC0) == 0x80;
  };
  while (from > 0 && inside(from)) from--;
  size_t end = std::min(text.size(), from + count);
  while (end > from && inside(end)) end--;
  return text.substr(from, end - from);
}

std::string seen_difference(const std::string &want, const std::string &got) {
  size_t at = 0;
  while (at < want.size() && at < got.size() && want[at] == got[at]) at++;
  const size_t from = at > 12 ? at - 12 : 0;
  return "at text offset " + std::to_string(at) + ": source …" + window(want, from, 32) +
         "…, got …" + window(got, from, 32) + "…";
}

// What a read returned: the answer as JSON text, or the error the library reported for it. Each
// library names its own failure (yyjson `yyjson_read_err`, RapidJSON `GetParseError`, simdjson
// `error_code`); a bare empty string threw that away and left "call failed" with no reason.
struct Answer {
  std::string json;
  std::string error;
  Answer(std::string j = "", std::string e = "") : json(std::move(j)), error(std::move(e)) {}
  Answer(const char *j) : json(j) {}
};

std::string written(yyjson_doc *doc);

Answer yy_answer(const char *data, size_t len, yyjson_read_flag flags) {
  yyjson_read_err err;
  // Without YYJSON_READ_INSITU yyjson never writes to the input, so the cast is safe.
  yyjson_doc *doc = yyjson_read_opts(const_cast<char *>(data), len, flags, nullptr, &err);
  if (doc == nullptr)
    return {"", std::string("yyjson: ") + err.msg + " at byte " + std::to_string(err.pos)};
  return {written(doc)};
}

std::string rapid_error(const rapidjson::Document &d) {
  return std::string("RapidJSON: ") + rapidjson::GetParseError_En(d.GetParseError()) + " at byte " +
         std::to_string(d.GetErrorOffset());
}

std::string simd_error(simdjson::error_code code) {
  return std::string("simdjson: ") + simdjson::error_message(code);
}

// The first error the on-demand walk met: `walk` returns only a bool to stay cheap inside the
// timing, so the code is kept here for the checked call and reset before it.
simdjson::error_code walk_error = simdjson::SUCCESS;
bool failed(simdjson::error_code code) {
  if (walk_error == simdjson::SUCCESS) walk_error = code;
  return false;
}
bool ok(simdjson::error_code code) { return code == simdjson::SUCCESS || failed(code); }

std::string written(yyjson_doc *doc) {
  if (doc == nullptr) return "";
  size_t len = 0;
  char *out = yyjson_write(doc, 0, &len);
  std::string s = out ? std::string(out, len) : "";
  std::free(out);
  yyjson_doc_free(doc);
  return s;
}

std::string rapid_written(const rapidjson::Document &d) {
  rapidjson::StringBuffer buffer;
  rapidjson::Writer<rapidjson::StringBuffer> writer(buffer);
  d.Accept(writer);
  return std::string(buffer.GetString(), buffer.GetSize());
}

constexpr unsigned RAPID_JSONC = rapidjson::kParseCommentsFlag | rapidjson::kParseTrailingCommasFlag;
constexpr yyjson_read_flag YY_JSONC = YYJSON_READ_ALLOW_COMMENTS | YYJSON_READ_ALLOW_TRAILING_COMMAS;

// Calls `each(start, length)` per non-blank line. Runs inside the timing: splitting is part of
// reading JSONL one record per call, as in the Rust lines rows.
template <typename F> void lines(const std::string &text, F &&each) {
  size_t at = 0;
  while (at < text.size()) {
    const void *nl = std::memchr(text.data() + at, '\n', text.size() - at);
    size_t end = nl ? static_cast<const char *>(nl) - text.data() : text.size();
    size_t a = at, b = end;
    while (a < b && (text[a] == ' ' || text[a] == '\t' || text[a] == '\r')) a++;
    while (b > a && (text[b - 1] == ' ' || text[b - 1] == '\t' || text[b - 1] == '\r')) b--;
    if (b > a) each(a, b - a);
    at = end + 1;
  }
}

// Emit what the lazy reader actually visited. Counts and numeric sums survive
// swaps. The timed walk uses the same getters without building a retained tree.
using Writer = rapidjson::Writer<rapidjson::StringBuffer>;
bool walk(simdjson::ondemand::value v, Writer *out) {
  simdjson::ondemand::json_type type;
  if (!ok(v.type().get(type))) return false;
  switch (type) {
  case simdjson::ondemand::json_type::array:
    if (out) out->StartArray();
    for (auto item : v.get_array()) {
      simdjson::ondemand::value child;
      if (!ok(item.get(child)) || !walk(child, out)) return false;
    }
    return !out || out->EndArray();
  case simdjson::ondemand::json_type::object:
    if (out) out->StartObject();
    for (auto field : v.get_object()) {
      std::string_view key;
      simdjson::ondemand::value child;
      if (!ok(field.unescaped_key().get(key)) || !ok(field.value().get(child))) return false;
      if (out) out->Key(key.data(), key.size());
      if (!walk(child, out)) return false;
    }
    return !out || out->EndObject();
  case simdjson::ondemand::json_type::string: {
    std::string_view text;
    if (!ok(v.get_string().get(text))) return false;
    return !out || out->String(text.data(), text.size());
  }
  case simdjson::ondemand::json_type::number: {
    simdjson::ondemand::number n;
    if (!ok(v.get_number().get(n))) return false;
    if (!out) return true;
    if (n.is_int64()) return out->Int64(n.get_int64());
    if (n.is_uint64()) return out->Uint64(n.get_uint64());
    return n.is_double() && out->Double(n.get_double());
  }
  case simdjson::ondemand::json_type::boolean: {
    bool b;
    return ok(v.get_bool().get(b)) && (!out || out->Bool(b));
  }
  default: {
    bool nil;
    return ok(v.is_null().get(nil)) && nil && (!out || out->Null());
  }
  }
}

}  // namespace

int main() {
  std::string input((std::istreambuf_iterator<char>(std::cin)), std::istreambuf_iterator<char>());
  yyjson_doc *payload = yyjson_read(input.data(), input.size(), 0);
  yyjson_val *root = payload ? yyjson_doc_get_root(payload) : nullptr;
  yyjson_val *cases = root ? yyjson_obj_get(root, "cases") : nullptr;
  yyjson_val *wants = root ? yyjson_obj_get(root, "wants") : nullptr;
  // Each recorded reader's owed documents (`inspection-scope.ts` `owedBy`): the record, not this
  // file, decides what is timed. A reader with no record runs everything, so the audit reports it.
  // Copied out: `payload` is freed before the readers run.
  std::map<std::string, std::vector<std::string>> owed;
  if (yyjson_val *map = root ? yyjson_obj_get(root, "owed") : nullptr) {
    size_t i, n, j, m;
    yyjson_val *key, *jobs, *job;
    yyjson_obj_foreach(map, i, n, key, jobs) {
      auto &list = owed[yyjson_get_str(key)];
      yyjson_arr_foreach(jobs, j, m, job) list.emplace_back(yyjson_get_str(job));
    }
  }
  auto is_owed = [&](const char *name, const char *job) {
    auto found = owed.find(name);
    return found == owed.end() ||
           std::find(found->second.begin(), found->second.end(), job) != found->second.end();
  };
  auto text_of = [&](const char *job) {
    yyjson_val *v = cases ? yyjson_obj_get(cases, job) : nullptr;
    return v && yyjson_is_str(v) ? std::string(yyjson_get_str(v), yyjson_get_len(v)) : std::string();
  };
  auto want_of = [&](const char *job) {
    yyjson_val *v = wants ? yyjson_obj_get(wants, job) : nullptr;
    if (v == nullptr) return std::string();
    size_t len = 0;
    char *out = yyjson_val_write(v, 0, &len);
    std::string s = out ? std::string(out, len) : "";
    std::free(out);
    return s;
  };
  const std::string clean = text_of("clean"), jsonc = text_of("jsonc"), jsonl = text_of("jsonl");
  const std::string want_clean = want_of("clean"), want_jsonc = want_of("jsonc"),
                    want_jsonl = want_of("jsonl");
  yyjson_doc_free(payload);
  if (clean.empty() || want_clean.empty()) {
    std::fprintf(stderr, "stdin carries no clean case or no expected value for it\n");
    return 1;
  }

  // name -> "\"job\":observation,..." ; printed as one object per reader. Keyed by name, never by
  // run of consecutive calls: grouping consecutive cells printed a reader twice once another
  // reader's measure sat between two of its own, and the JSON reader kept only the second object,
  // silently dropping the first's cells (yyjson's clean rate vanished behind "yyjson raw numbers").
  std::map<std::string, std::string> cells_of;
  auto emit = [&](const char *name, const char *job, const std::string &observation) {
    std::string &cells = cells_of[name];
    if (!cells.empty()) cells += ",";
    cells += std::string("\"") + job + "\":" + observation;
  };
  auto add = [&](const char *name, const char *job, size_t bytes, double ns) {
    const double mb = static_cast<double>(bytes) / 1024.0 / 1024.0;
    emit(name, job, std::to_string(mb / (ns / 1e9)));
  };
  // Times `run` only when `answer` equals the expected value; a rejection is reported, unrated, with
  // what the check saw. A library error (a whole document, or any JSONL record) is a call that gave
  // no answer: "call failed" with the library's message. Only a parsed answer holding other values
  // is "answer differs", with where it departs from the expected one.
  auto measure = [&](const char *name, const char *job, const std::string &text,
                     const std::string &want, const Answer &answer, auto &&run) {
    if (!is_owed(name, job) || text.empty() || want.empty()) return;
    if (!answer.error.empty() || answer.json.empty()) {
      emit(name, job,
           answer.error.empty()
               ? std::string("\"call failed\"")
               : "{\"verdict\":\"call failed\",\"seen\":" +
                     quoted(answer.error.size() > 120 ? window(answer.error, 0, 119) + "…"
                                                      : answer.error) +
                     "}");
      std::fprintf(stderr, "%s on %s: call failed: %s\n", name, job, answer.error.c_str());
      return;
    }
    const std::string got = canonical(answer.json), expected = canonical(want);
    if (got != expected) {
      emit(name, job,
           "{\"verdict\":\"answer differs\",\"seen\":" + quoted(seen_difference(expected, got)) +
               "}");
      std::fprintf(stderr, "%s on %s: answer differs from the expected value; no rate\n", name, job);
      return;
    }
    add(name, job, text.size(), estimate_ns(run));
  };

  // yyjson: no copy, a new document per call.
  measure("yyjson", "clean", clean, want_clean, yy_answer(clean.data(), clean.size(), 0), [&] {
            yyjson_doc *doc = yyjson_read(clean.data(), clean.size(), 0);
            sink = sink + yyjson_doc_get_val_count(doc);
            yyjson_doc_free(doc);
          });
  // yyjson keeping numbers as their source text: the same work as this crate's yyjson copy, which
  // never converts numbers, so the copy meets its origin in one comparison instead of ranking
  // apart from a converting yyjson. The answer is respelled by a converting read (`canonical`),
  // so the check compares values, never number spelling.
  measure("yyjson raw numbers", "clean", clean, want_clean,
          yy_answer(clean.data(), clean.size(), YYJSON_READ_NUMBER_AS_RAW), [&] {
            yyjson_doc *doc = yyjson_read(clean.data(), clean.size(), YYJSON_READ_NUMBER_AS_RAW);
            sink = sink + yyjson_doc_get_val_count(doc);
            yyjson_doc_free(doc);
          });
  measure("yyjson", "jsonc", jsonc, want_jsonc, yy_answer(jsonc.data(), jsonc.size(), YY_JSONC), [&] {
            yyjson_doc *doc = yyjson_read(jsonc.data(), jsonc.size(), YY_JSONC);
            sink = sink + yyjson_doc_get_val_count(doc);
            yyjson_doc_free(doc);
          });
  {
    std::string all = "[", error;
    size_t record = 0;
    lines(jsonl, [&](size_t at, size_t len) {
      const Answer one = yy_answer(jsonl.data() + at, len, 0);
      if (error.empty() && !one.error.empty())
        error = "record " + std::to_string(record) + ": " + one.error;
      all += (all.size() > 1 ? "," : "") + one.json;
      record++;
    });
    measure("yyjson", "jsonl", jsonl, want_jsonl, Answer(all + "]", error), [&] {
      lines(jsonl, [&](size_t at, size_t len) {
        yyjson_doc *doc = yyjson_read(jsonl.data() + at, len, 0);
        sink = sink + yyjson_doc_get_val_count(doc);
        yyjson_doc_free(doc);
      });
    });
  }

  // RapidJSON: a new Document per call.
  {
    rapidjson::Document d;
    d.Parse(clean.data(), clean.size());
    measure("rapidjson", "clean", clean, want_clean,
            d.HasParseError() ? Answer("", rapid_error(d)) : Answer(rapid_written(d)), [&] {
      rapidjson::Document doc;
      doc.Parse(clean.data(), clean.size());
      sink = sink + !doc.HasParseError();
    });
  }
  {
    rapidjson::Document d;
    d.Parse<RAPID_JSONC>(jsonc.data(), jsonc.size());
    measure("rapidjson", "jsonc", jsonc, want_jsonc,
            d.HasParseError() ? Answer("", rapid_error(d)) : Answer(rapid_written(d)), [&] {
      rapidjson::Document doc;
      doc.Parse<RAPID_JSONC>(jsonc.data(), jsonc.size());
      sink = sink + !doc.HasParseError();
    });
  }
  {
    std::string all = "[", error;
    size_t record = 0;
    lines(jsonl, [&](size_t at, size_t len) {
      rapidjson::Document d;
      d.Parse(jsonl.data() + at, len);
      if (error.empty() && d.HasParseError())
        error = "record " + std::to_string(record) + ": " + rapid_error(d);
      all += (all.size() > 1 ? "," : "") + (d.HasParseError() ? std::string() : rapid_written(d));
      record++;
    });
    measure("rapidjson", "jsonl", jsonl, want_jsonl, Answer(all + "]", error), [&] {
      lines(jsonl, [&](size_t at, size_t len) {
        rapidjson::Document doc;
        doc.Parse(jsonl.data() + at, len);
        sink = sink + !doc.HasParseError();
      });
    });
  }

  // simdjson: the padding copy is input preparation simdjson demands of every caller, made once
  // like the other rows' input string; one parser is reused across calls, its documented use.
  simdjson::dom::parser parser;
  {
    simdjson::padded_string ps(clean);
    simdjson::dom::element doc;
    const simdjson::error_code code = parser.parse(ps).get(doc);
    const Answer answer = code ? Answer("", simd_error(code)) : Answer(simdjson::minify(doc));
    measure("simdjson", "clean", clean, want_clean, answer, [&] {
      simdjson::dom::element e;
      if (parser.parse(ps).get(e) == simdjson::SUCCESS) sink = sink + 1;
    });
  }
  if (!jsonl.empty()) {
    simdjson::padded_string ps(jsonl);
    std::string all = "[", error;
    size_t record = 0;
    simdjson::dom::document_stream stream;
    if (const simdjson::error_code code = parser.parse_many(ps).get(stream))
      error = simd_error(code);
    else
      for (auto item : stream) {
        simdjson::dom::element e;
        const simdjson::error_code one = item.get(e);
        if (error.empty() && one)
          error = "record " + std::to_string(record) + ": " + simd_error(one);
        all += (all.size() > 1 ? "," : "") + (one ? std::string() : std::string(simdjson::minify(e)));
        record++;
      }
    measure("simdjson", "jsonl", jsonl, want_jsonl, Answer(all + "]", error), [&] {
      simdjson::dom::document_stream s;
      if (parser.parse_many(ps).get(s)) return;
      for (auto item : s) {
        simdjson::dom::element e;
        sink = sink + !item.get(e);
      }
    });
  }

  simdjson::ondemand::parser od;
  auto visit = [&](const char *job, const std::string &text, const std::string &want, auto read) {
    rapidjson::StringBuffer buffer;
    Writer writer(buffer);
    walk_error = simdjson::SUCCESS;
    const Answer answer =
        read(&writer) ? Answer(std::string(buffer.GetString(), buffer.GetSize()))
                      : Answer("", walk_error ? simd_error(walk_error)
                                              : "simdjson ondemand: a value it could not write");
    measure("simdjson ondemand", job, text, want, answer, [&] { sink = sink + read(nullptr); });
  };
  {
    simdjson::padded_string ps(clean);
    visit("clean", clean, want_clean, [&](Writer *out) {
      simdjson::ondemand::document doc;
      simdjson::ondemand::value v;
      return ok(od.iterate(ps).get(doc)) && ok(doc.get_value().get(v)) && walk(v, out);
    });
  }
  if (!jsonl.empty() && !want_jsonl.empty()) {
    simdjson::padded_string ps(jsonl);
    visit("jsonl", jsonl, want_jsonl, [&](Writer *out) {
      simdjson::ondemand::document_stream stream;
      if (!ok(od.iterate_many(ps).get(stream))) return false;
      if (out) out->StartArray();
      for (auto item : stream) {
        simdjson::ondemand::document_reference doc;
        simdjson::ondemand::value v;
        if (!ok(item.get(doc)) || !ok(doc.get_value().get(v)) || !walk(v, out)) return false;
      }
      return !out || out->EndArray();
    });
  }
  std::string rates;
  for (const auto &[name, cells] : cells_of) {
    if (!rates.empty()) rates += ",";
    rates += "\"" + name + "\":{" + cells + "}";
  }

  std::printf("{\"runtime\":\"native yyjson %s rapidjson %s simdjson %s\",\"rates\":{%s}}\n",
              YYJSON_VERSION_STRING, RAPIDJSON_VERSION_STRING, SIMDJSON_VERSION, rates.c_str());
  return 0;
}
