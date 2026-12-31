// In-process C and C++ rival subjects for `insn.ts`: yyjson and
// simdjson, compiled by `build.rs` from the sources `bench-files.ts` pins by digest. Each entry does
// exactly what the library's own benchmarks time for the job and returns 0 only for a refusal.
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <set>
#include <string_view>
#include <vector>

#include "simdjson.h"
#include "yyjson.h"

extern "C" {

// yyjson's DOM parse (`yyjson_read`: copies the input into its own document) then frees it, as
// every parse subject drops its tree inside the counted call.
size_t pjr_yyjson_parse(const uint8_t *input, size_t len) {
  yyjson_doc *doc = yyjson_read(reinterpret_cast<const char *>(input), len, 0);
  if (doc == nullptr) return 0;
  yyjson_doc_free(doc);
  return 1;
}

// yyjson keeping every number as its source text (`YYJSON_READ_NUMBER_AS_RAW`): the same number
// delivery as `ours` and `sonic-rs-rawnumber`, so it judges the `ours` parse rows.
size_t pjr_yyjson_parse_raw(const uint8_t *input, size_t len) {
  yyjson_doc *doc = yyjson_read(reinterpret_cast<const char *>(input), len, YYJSON_READ_NUMBER_AS_RAW);
  if (doc == nullptr) return 0;
  yyjson_doc_free(doc);
  return 1;
}

// yyjson_benchmark's `yyjson_fast` reader (`src/wrapper_yyjson.c` `reader_measure_yyjson_fast`):
// `YYJSON_READ_INSITU` on a buffer the caller owns, with a pool allocator sized once by
// `yyjson_read_max_memory_usage`, so a parse allocates nothing. Both buffers are kept across calls
// as a caller reusing them would; unlike that benchmark, the copy of the input into the mutable
// buffer is counted, since our callers hold read-only bytes (as the simd-json subjects count it).
static size_t yyjson_fast(const uint8_t *input, size_t len, yyjson_read_flag flag) {
  thread_local std::vector<uint8_t> dat;
  thread_local std::vector<uint8_t> pool;
  thread_local size_t pool_for = SIZE_MAX;
  flag |= YYJSON_READ_INSITU;
  if (pool_for != len) {
    pool.resize(yyjson_read_max_memory_usage(len, flag));
    pool_for = len;
  }
  yyjson_alc alc;
  yyjson_alc_pool_init(&alc, pool.data(), pool.size());
  dat.resize(len + 4);
  memcpy(dat.data(), input, len);
  memset(dat.data() + len, 0, 4);
  yyjson_doc *doc = yyjson_read_opts(reinterpret_cast<char *>(dat.data()), len, flag, &alc, nullptr);
  if (doc == nullptr) return 0;
  yyjson_doc_free(doc);
  return 1;
}

size_t pjr_yyjson_fast(const uint8_t *input, size_t len) {
  return yyjson_fast(input, len, 0);
}
size_t pjr_yyjson_fast_raw(const uint8_t *input, size_t len) {
  return yyjson_fast(input, len, YYJSON_READ_NUMBER_AS_RAW);
}

// simdjson's DOM parse with one parser kept across calls, its documented use (the parser owns the
// tape and string buffers and reuses them; a parser per call is not how callers use it).
// `realloc_if_needed` copies the input into a padded buffer, which a caller holding a plain
// `&[u8]` must pay, as sonic-rs and simd-json subjects pay their copies.
size_t pjr_simdjson_dom_parse(const uint8_t *input, size_t len) {
  thread_local simdjson::dom::parser parser;
  simdjson::dom::element root;
  if (parser.parse(input, len, true).get(root) != simdjson::SUCCESS) return 0;
  return 1;
}

// Write-only, as the Rust write-only subjects do (`jobs::write_held`): the tree is parsed once per
// input and only the write is counted. yyjson's writer returns a buffer it allocated, which the
// caller frees: that is its API, so the free is counted too.
static size_t yyjson_write_held(const uint8_t *input, size_t len, yyjson_write_flag flag);
size_t pjr_yyjson_write(const uint8_t *input, size_t len) { return yyjson_write_held(input, len, 0); }
size_t pjr_yyjson_write_pretty(const uint8_t *input, size_t len) {
  return yyjson_write_held(input, len, YYJSON_WRITE_PRETTY);
}
static size_t yyjson_write_held(const uint8_t *input, size_t len, yyjson_write_flag flag) {
  thread_local yyjson_doc *held = nullptr;
  thread_local const uint8_t *held_ptr = nullptr;
  thread_local size_t held_len = 0;
  if (held == nullptr || held_ptr != input || held_len != len) {
    if (held != nullptr) yyjson_doc_free(held);
    held = yyjson_read(reinterpret_cast<const char *>(input), len, 0);
    held_ptr = input;
    held_len = len;
    if (held == nullptr) return 0;
  }
  size_t written = 0;
  char *text = yyjson_write(held, flag, &written);
  if (text == nullptr) return 0;
  free(text);
  return written;
}

// simdjson's writer (`simdjson::minify` of a DOM element) on a tree parsed once per input; the
// parser that owns the tree is kept beside it.
size_t pjr_simdjson_write(const uint8_t *input, size_t len) {
  thread_local simdjson::dom::parser parser;
  thread_local simdjson::dom::element root;
  thread_local const uint8_t *held_ptr = nullptr;
  thread_local size_t held_len = 0;
  if (held_ptr != input || held_len != len) {
    held_ptr = nullptr;
    if (parser.parse(input, len, true).get(root) != simdjson::SUCCESS) return 0;
    held_ptr = input;
    held_len = len;
  }
  return simdjson::minify(root).size();
}

// Many roots (JSONL), each built into a DOM and dropped, as the Rust `many` subjects do.
// simdjson's own multi-document reader (`dom::parser::parse_many`: one stage-1 pass over batches of
// many records), with its default batch size.
size_t pjr_simdjson_many(const uint8_t *input, size_t len) {
  thread_local simdjson::dom::parser parser;
  simdjson::dom::document_stream stream;
  if (parser.parse_many(input, len).get(stream) != simdjson::SUCCESS) return 0;
  size_t roots = 0;
  for (auto doc : stream) {
    if (doc.error() == simdjson::SUCCESS) roots++;
  }
  return roots;
}

// yyjson has no multi-root reader; `YYJSON_READ_STOP_WHEN_DONE` parses one root and reports where
// it ended, so the caller loops from there (yyjson's documented way to read concatenated JSON).
size_t pjr_yyjson_many(const uint8_t *input, size_t len) {
  size_t roots = 0, at = 0;
  while (at < len) {
    while (at < len && (input[at] == ' ' || input[at] == '\n' || input[at] == '\r' || input[at] == '\t')) at++;
    if (at == len) break;
    yyjson_doc *doc = yyjson_read_opts(
        const_cast<char *>(reinterpret_cast<const char *>(input + at)), len - at,
        YYJSON_READ_STOP_WHEN_DONE, nullptr, nullptr);
    if (doc == nullptr) break;
    at += yyjson_doc_get_read_size(doc);
    yyjson_doc_free(doc);
    roots++;
  }
  return roots;
}

}  // extern "C"

// The bench's JSONPath walk (`trees::query`, rust/bench/src/trees.rs) over each library's DOM, so
// these rivals answer the `rs-*` query rows exactly as the Rust tree crates do: parse, walk every
// step breadth-first, deliver each match (in text mode, written out as compact JSON).
// Steps arrive encoded by `main.rs` `native_steps`: 'K' u32 length + key bytes, 'I' u64 index,
// 'A' any child, 'D' the node and every descendant in document order.
namespace {

struct Yy {
  using Node = yyjson_val *;
  static Node member(Node n, std::string_view key) {
    return yyjson_is_obj(n) ? yyjson_obj_getn(n, key.data(), key.size()) : nullptr;
  }
  static Node index(Node n, uint64_t at) { return yyjson_is_arr(n) ? yyjson_arr_get(n, at) : nullptr; }
  template <class F> static void children(Node n, F &&push) {
    if (yyjson_is_arr(n)) {
      size_t i, max;
      yyjson_val *v;
      yyjson_arr_foreach(n, i, max, v) push(v);
    } else if (yyjson_is_obj(n)) {
      size_t i, max;
      yyjson_val *k, *v;
      yyjson_obj_foreach(n, i, max, k, v) push(v);
    }
  }
  static void deliver(Node n, bool text) {
    if (!text) {
      asm volatile("" : : "r"(n) : "memory");
      return;
    }
    size_t len = 0;
    char *out = yyjson_val_write(n, 0, &len);
    asm volatile("" : : "r"(out) : "memory");
    free(out);
  }
};

struct Simd {
  using Node = simdjson::dom::element;
  static bool member(Node n, std::string_view key, Node &out) {
    simdjson::dom::object o;
    return n.get(o) == simdjson::SUCCESS && o.at_key(key).get(out) == simdjson::SUCCESS;
  }
  static bool index(Node n, uint64_t at, Node &out) {
    simdjson::dom::array a;
    return n.get(a) == simdjson::SUCCESS && a.at(at).get(out) == simdjson::SUCCESS;
  }
  template <class F> static void children(Node n, F &&push) {
    simdjson::dom::array a;
    simdjson::dom::object o;
    if (n.get(a) == simdjson::SUCCESS) {
      for (auto v : a) push(v);
    } else if (n.get(o) == simdjson::SUCCESS) {
      for (auto field : o) push(field.value);
    }
  }
  static void deliver(Node n, bool text) {
    if (!text) {
      asm volatile("" : : "r"(&n) : "memory");
      return;
    }
    std::string out = simdjson::minify(n);
    asm volatile("" : : "r"(out.data()) : "memory");
  }
};

template <class T, class Get>
size_t walk(typename T::Node root, const uint8_t *steps, size_t steps_len, bool text, Get get) {
  using Node = typename T::Node;
  std::vector<Node> nodes{root}, next, stack, kids;
  bool descended = false;
  size_t at = 0;
  while (at < steps_len) {
    uint8_t tag = steps[at++];
    next.clear();
    std::string_view key;
    uint64_t index = 0;
    if (tag == 'K') {
      uint32_t n;
      memcpy(&n, steps + at, 4);
      key = std::string_view(reinterpret_cast<const char *>(steps + at + 4), n);
      at += 4 + n;
    } else if (tag == 'I') {
      memcpy(&index, steps + at, 8);
      at += 8;
    }
    // A nested descendant search needs each occurrence once. Both DOMs provide identity
    // (yyjson node address or simdjson tape index), including for equal scalar values.
    bool overlap = tag == 'D' && descended && nodes.size() > 1;
    std::set<Node> pending;
    if (overlap) pending.insert(nodes.begin(), nodes.end());
    descended |= tag == 'D';
    for (Node node : nodes) {
      switch (tag) {
        case 'K': get.member(node, key, next); break;
        case 'I': get.index(node, index, next); break;
        case 'A': T::children(node, [&](Node c) { next.push_back(c); }); break;
        default: {
          if (overlap && !pending.erase(node)) break;
          stack.assign(1, node);
          while (!stack.empty()) {
            Node top = stack.back();
            stack.pop_back();
            if (overlap) pending.erase(top);
            next.push_back(top);
            kids.clear();
            T::children(top, [&](Node c) { kids.push_back(c); });
            stack.insert(stack.end(), kids.rbegin(), kids.rend());
          }
        }
      }
    }
    std::swap(nodes, next);
  }
  for (Node n : nodes) T::deliver(n, text);
  return nodes.size() + 1;
}

struct YyGet {
  void member(yyjson_val *n, std::string_view k, std::vector<yyjson_val *> &out) {
    if (yyjson_val *v = Yy::member(n, k)) out.push_back(v);
  }
  void index(yyjson_val *n, uint64_t i, std::vector<yyjson_val *> &out) {
    if (yyjson_val *v = Yy::index(n, i)) out.push_back(v);
  }
};
struct SimdGet {
  void member(simdjson::dom::element n, std::string_view k, std::vector<simdjson::dom::element> &out) {
    simdjson::dom::element v;
    if (Simd::member(n, k, v)) out.push_back(v);
  }
  void index(simdjson::dom::element n, uint64_t i, std::vector<simdjson::dom::element> &out) {
    simdjson::dom::element v;
    if (Simd::index(n, i, v)) out.push_back(v);
  }
};

// A direct path read On-Demand, simdjson's own route for it: nothing off the path is parsed. It
// moves forward only and takes each value once, so `..` steps, whose matches can hold further
// matches, stay on the DOM walk.
bool is_direct(const uint8_t *steps, size_t steps_len) {
  for (size_t at = 0; at < steps_len;) {
    uint8_t tag = steps[at++];
    if (tag == 'D') return false;
    if (tag == 'I') at += 8;
    if (tag == 'K') {
      uint32_t n;
      memcpy(&n, steps + at, 4);
      at += 4 + n;
    }
  }
  return true;
}

// Adds the matches under `node` to `found`; false on damaged input.
bool follow(simdjson::ondemand::value node, const uint8_t *steps, size_t steps_len, bool text,
            size_t &found) {
  if (steps_len == 0) {
    std::string_view raw;
    if (node.raw_json().get(raw) != simdjson::SUCCESS) return false;
    ++found;
    if (!text) {
      asm volatile("" : : "r"(raw.data()) : "memory");
      return true;
    }
    thread_local simdjson::dom::parser parser;
    simdjson::dom::element hit;
    if (parser.parse(raw.data(), raw.size(), true).get(hit) != simdjson::SUCCESS) return false;
    Simd::deliver(hit, true);
    return true;
  }
  simdjson::ondemand::json_type type;
  if (node.type().get(type) != simdjson::SUCCESS) return false;
  const bool is_array = type == simdjson::ondemand::json_type::array;
  const bool is_object = type == simdjson::ondemand::json_type::object;
  simdjson::ondemand::value child;
  if (steps[0] == 'K') {
    if (!is_object) return true;
    uint32_t n;
    memcpy(&n, steps + 1, 4);
    std::string_view key(reinterpret_cast<const char *>(steps + 5), n);
    auto error = node.find_field_unordered(key).get(child);
    if (error == simdjson::NO_SUCH_FIELD) return true;
    return error == simdjson::SUCCESS && follow(child, steps + 5 + n, steps_len - 5 - n, text, found);
  }
  if (steps[0] == 'I') {
    if (!is_array) return true;
    uint64_t index;
    memcpy(&index, steps + 1, 8);
    simdjson::ondemand::array items;
    if (node.get_array().get(items) != simdjson::SUCCESS) return false;
    auto error = items.at(index).get(child);
    if (error == simdjson::INDEX_OUT_OF_BOUNDS) return true;
    return error == simdjson::SUCCESS && follow(child, steps + 9, steps_len - 9, text, found);
  }
  if (is_array) {
    simdjson::ondemand::array items;
    if (node.get_array().get(items) != simdjson::SUCCESS) return false;
    for (auto item : items)
      if (item.get(child) != simdjson::SUCCESS || !follow(child, steps + 1, steps_len - 1, text, found))
        return false;
  } else if (is_object) {
    simdjson::ondemand::object members;
    if (node.get_object().get(members) != simdjson::SUCCESS) return false;
    for (auto member : members)
      if (member.value().get(child) != simdjson::SUCCESS ||
          !follow(child, steps + 1, steps_len - 1, text, found))
        return false;
  }
  return true;
}

}  // namespace

extern "C" {

size_t pjr_yyjson_query(const uint8_t *input, size_t len, const uint8_t *steps, size_t steps_len,
                        bool text) {
  yyjson_doc *doc = yyjson_read(reinterpret_cast<const char *>(input), len, 0);
  if (doc == nullptr) return 0;
  size_t found = walk<Yy>(yyjson_doc_get_root(doc), steps, steps_len, text, YyGet{});
  yyjson_doc_free(doc);
  return found;
}

size_t pjr_simdjson_query(const uint8_t *input, size_t len, const uint8_t *steps, size_t steps_len,
                          bool text) {
  if (is_direct(steps, steps_len)) {
    thread_local simdjson::ondemand::parser reader;
    simdjson::padded_string padded(reinterpret_cast<const char *>(input), len);
    simdjson::ondemand::document doc;
    simdjson::ondemand::value top;
    size_t found = 0;
    if (reader.iterate(padded).get(doc) != simdjson::SUCCESS ||
        doc.get_value().get(top) != simdjson::SUCCESS || !follow(top, steps, steps_len, text, found))
      return 0;
    return found + 1;
  }
  thread_local simdjson::dom::parser parser;
  simdjson::dom::element root;
  if (parser.parse(input, len, true).get(root) != simdjson::SUCCESS) return 0;
  return walk<Simd>(root, steps, steps_len, text, SimdGet{});
}

}  // extern "C"

// The bench's other tree walks (`trees.rs`: key-prefix, key-wide, shape, search, path-each,
// path-index, value-prefix, value-equals, occurrences), each a line-for-line port over the
// library's DOM so these rivals answer the same rows the Rust tree crates do. `Dom` adapts one
// library: `items` and `members` return false when the node is not that container.
#include <string>
#include <unordered_map>
#include <utility>

namespace {

struct YyDom {
  using Node = yyjson_val *;
  template <class F> static bool items(Node n, F &&each) {
    if (!yyjson_is_arr(n)) return false;
    size_t i, max;
    yyjson_val *v;
    yyjson_arr_foreach(n, i, max, v) each(v);
    return true;
  }
  template <class F> static bool members(Node n, F &&each) {
    if (!yyjson_is_obj(n)) return false;
    size_t i, max;
    yyjson_val *k, *v;
    yyjson_obj_foreach(n, i, max, k, v) each(std::string_view(yyjson_get_str(k), yyjson_get_len(k)), v);
    return true;
  }
  static bool member(Node n, std::string_view key, Node &out) {
    out = yyjson_is_obj(n) ? yyjson_obj_getn(n, key.data(), key.size()) : nullptr;
    return out != nullptr;
  }
  static bool index(Node n, size_t at, Node &out) {
    out = yyjson_is_arr(n) ? yyjson_arr_get(n, at) : nullptr;
    return out != nullptr;
  }
  static bool text(Node n, std::string_view &out) {
    if (!yyjson_is_str(n)) return false;
    out = std::string_view(yyjson_get_str(n), yyjson_get_len(n));
    return true;
  }
  // The crate's kind bits (`trees.rs`: null 1, bool 2, number 4, string 8, array 16, object 32).
  static uint8_t kind(Node n) {
    switch (yyjson_get_type(n)) {
      case YYJSON_TYPE_NULL: return 1;
      case YYJSON_TYPE_BOOL: return 2;
      case YYJSON_TYPE_NUM: return 4;
      case YYJSON_TYPE_STR: return 8;
      case YYJSON_TYPE_ARR: return 16;
      default: return 32;
    }
  }
  static void deliver(Node n, bool text) { Yy::deliver(n, text); }
};

struct SimdDom {
  using Node = simdjson::dom::element;
  template <class F> static bool items(Node n, F &&each) {
    simdjson::dom::array a;
    if (n.get(a) != simdjson::SUCCESS) return false;
    for (auto v : a) each(v);
    return true;
  }
  template <class F> static bool members(Node n, F &&each) {
    simdjson::dom::object o;
    if (n.get(o) != simdjson::SUCCESS) return false;
    for (auto field : o) each(field.key, field.value);
    return true;
  }
  static bool member(Node n, std::string_view key, Node &out) { return Simd::member(n, key, out); }
  static bool index(Node n, size_t at, Node &out) { return Simd::index(n, at, out); }
  static bool text(Node n, std::string_view &out) { return n.get(out) == simdjson::SUCCESS; }
  static uint8_t kind(Node n) {
    switch (n.type()) {
      case simdjson::dom::element_type::NULL_VALUE: return 1;
      case simdjson::dom::element_type::BOOL: return 2;
      case simdjson::dom::element_type::STRING: return 8;
      case simdjson::dom::element_type::ARRAY: return 16;
      case simdjson::dom::element_type::OBJECT: return 32;
      default: return 4;
    }
  }
  static void deliver(Node n, bool text) { Simd::deliver(n, text); }
};

// Job ids, matching `main.rs` `NativeJob`.
enum Job : uint32_t {
  KEY_PREFIX = 1,
  KEY_WIDE,
  SHAPE,
  SEARCH_FREQUENT,
  SEARCH_RARE,
  PATH_EACH,
  PATH_INDEX,
  VALUE_PREFIX,
  VALUE_EQUALS,
  OCCURRENCES,
};

template <class D> size_t search(typename D::Node root, std::string_view key, bool text) {
  size_t found = 1;
  std::vector<typename D::Node> stack{root};
  while (!stack.empty()) {
    auto node = stack.back();
    stack.pop_back();
    if (!D::items(node, [&](auto item) { stack.push_back(item); })) {
      D::members(node, [&](std::string_view k, auto member) {
        if (k == key) {
          D::deliver(member, text);
          found++;
        }
        stack.push_back(member);
      });
    }
  }
  return found;
}

template <class D> size_t name_matches(typename D::Node root, bool prefix, bool text) {
  size_t found = 1;
  D::items(root, [&](auto item) {
    typename D::Node name;
    std::string_view s;
    if (D::member(item, "name", name) && D::text(name, s) &&
        (prefix ? (!s.empty() && s[0] == 'a') : s == "zzzz")) {
      D::deliver(name, text);
      found++;
    }
  });
  return found;
}

template <class D> size_t run_job(uint32_t job, typename D::Node root, bool text) {
  using Node = typename D::Node;
  switch (job) {
    case KEY_PREFIX: {
      size_t found = 0;
      D::items(root, [&](Node item) {
        D::members(item, [&](std::string_view key, Node value) {
          if (!key.empty() && key[0] == 'n') {
            D::deliver(value, text);
            found++;
          }
        });
      });
      return 1 + found;
    }
    case KEY_WIDE: {
      size_t found = 0;
      D::members(root, [&](std::string_view key, Node value) {
        if (key.substr(0, 2) == "k1") {
          D::deliver(value, text);
          found++;
        }
      });
      return 1 + found;
    }
    case SHAPE: {
      std::unordered_map<std::string, uint8_t> kinds;
      std::vector<std::pair<std::string, Node>> stack{{std::string(), root}};
      while (!stack.empty()) {
        auto [path, node] = std::move(stack.back());
        stack.pop_back();
        if (!D::items(node, [&](Node item) { stack.emplace_back(path + "[]", item); })) {
          D::members(node, [&](std::string_view key, Node member) {
            std::string p = path;
            p += '.';
            p += key;
            stack.emplace_back(std::move(p), member);
          });
        }
        kinds[path] |= D::kind(node);
      }
      return kinds.size();
    }
    case SEARCH_FREQUENT: return search<D>(root, "name", text);
    case SEARCH_RARE: return search<D>(root, "content", text);
    case PATH_EACH: {
      size_t found = 1;
      D::items(root, [&](Node item) {
        Node meta, n;
        if (D::member(item, "meta", meta) && D::member(meta, "n", n)) {
          D::deliver(n, text);
          found++;
        }
      });
      return found;
    }
    case PATH_INDEX: {
      Node e, hit;
      if (D::index(root, 3, e) && D::member(e, "name", hit)) {
        D::deliver(hit, text);
        return 2;
      }
      return 1;
    }
    case VALUE_PREFIX: return name_matches<D>(root, true, text);
    case VALUE_EQUALS: return name_matches<D>(root, false, text);
    case OCCURRENCES: {
      size_t found = 1;
      std::vector<std::pair<std::string, Node>> stack{{std::string("$"), root}};
      while (!stack.empty()) {
        auto [path, node] = std::move(stack.back());
        stack.pop_back();
        size_t at = 0;
        if (!D::items(node, [&](Node item) {
              stack.emplace_back(path + "[" + std::to_string(at) + "]", item);
              at++;
            })) {
          D::members(node, [&](std::string_view k, Node member) {
            std::string here = path + "['" + std::string(k) + "']";
            if (k == "name") {
              asm volatile("" : : "r"(here.data()) : "memory");
              if (text) D::deliver(member, true);
              found++;
            }
            stack.emplace_back(std::move(here), member);
          });
        }
      }
      return found;
    }
    default: return 0;
  }
}

}  // namespace

extern "C" {

size_t pjr_yyjson_job(uint32_t job, const uint8_t *input, size_t len, bool text) {
  yyjson_doc *doc = yyjson_read(reinterpret_cast<const char *>(input), len, 0);
  if (doc == nullptr) return 0;
  size_t out = run_job<YyDom>(job, yyjson_doc_get_root(doc), text);
  yyjson_doc_free(doc);
  return out;
}

size_t pjr_simdjson_job(uint32_t job, const uint8_t *input, size_t len, bool text) {
  thread_local simdjson::dom::parser parser;
  simdjson::dom::element root;
  if (parser.parse(input, len, true).get(root) != simdjson::SUCCESS) return 0;
  return run_job<SimdDom>(job, root, text);
}

}  // extern "C"

// `get`: the value at one JSON Pointer. yyjson parses the whole input and walks the pointer on
// its tree (`yyjson_doc_ptr_getn`), as its callers read one field; simdjson reads it On-Demand
// (`at_pointer`, skipping everything before the hit), its own lazy route, from a padded copy of
// the input that a caller holding plain bytes must make. Text mode writes the hit out as compact
// JSON, as the `-text` twins do.
extern "C" {

size_t pjr_yyjson_get(const uint8_t *input, size_t len, const char *ptr, size_t ptr_len, bool text) {
  yyjson_doc *doc = yyjson_read(reinterpret_cast<const char *>(input), len, 0);
  if (doc == nullptr) return 0;
  yyjson_val *hit = yyjson_doc_ptr_getn(doc, ptr, ptr_len);
  size_t out = 1;
  if (hit != nullptr) {
    if (text) {
      size_t n = 0;
      char *json = yyjson_val_write(hit, 0, &n);
      free(json);
      out += n;
    } else {
      out += 1;
    }
  }
  yyjson_doc_free(doc);
  return out;
}

size_t pjr_simdjson_get(const uint8_t *input, size_t len, const char *ptr, size_t ptr_len, bool text) {
  thread_local simdjson::ondemand::parser parser;
  simdjson::padded_string padded(reinterpret_cast<const char *>(input), len);
  simdjson::ondemand::document doc;
  if (parser.iterate(padded).get(doc) != simdjson::SUCCESS) return 0;
  simdjson::ondemand::value hit;
  if (doc.at_pointer(std::string_view(ptr, ptr_len)).get(hit) != simdjson::SUCCESS) return 1;
  if (!text) return 2;
  std::string_view raw;
  if (hit.raw_json().get(raw) != simdjson::SUCCESS) return 1;
  // Materialise the hit as compact text, as every `-text` twin does.
  simdjson::dom::parser dom;
  simdjson::dom::element element;
  if (dom.parse(raw.data(), raw.size(), true).get(element) != simdjson::SUCCESS) return 1;
  return 1 + simdjson::minify(element).size();
}

}  // extern "C"

// Parse, then use every value, as `walk` in `main.rs` does: count the values, add up the bytes of each
// text and key, and sum the numbers. Recursive, as a caller writes it.
namespace {
struct Digest {
  uint64_t nodes, text;
  double sum;
};

void walk(yyjson_val *value, Digest &d) {
  d.nodes++;
  switch (yyjson_get_type(value)) {
    case YYJSON_TYPE_ARR: {
      size_t at, count;
      yyjson_val *item;
      yyjson_arr_foreach(value, at, count, item) walk(item, d);
      break;
    }
    case YYJSON_TYPE_OBJ: {
      size_t at, count;
      yyjson_val *key, *member;
      yyjson_obj_foreach(value, at, count, key, member) {
        d.text += yyjson_get_len(key);
        walk(member, d);
      }
      break;
    }
    case YYJSON_TYPE_STR: d.text += yyjson_get_len(value); break;
    case YYJSON_TYPE_NUM: d.sum += yyjson_get_num(value); break;
    default: break;
  }
}

void walk(simdjson::dom::element value, Digest &d) {
  using simdjson::dom::element_type;
  d.nodes++;
  switch (value.type()) {
    case element_type::ARRAY:
      for (auto item : simdjson::dom::array(value)) walk(item, d);
      break;
    case element_type::OBJECT:
      for (auto member : simdjson::dom::object(value)) {
        d.text += member.key.size();
        walk(member.value, d);
      }
      break;
    case element_type::STRING: d.text += std::string_view(value).size(); break;
    case element_type::DOUBLE: d.sum += double(value); break;
    case element_type::INT64: d.sum += double(int64_t(value)); break;
    case element_type::UINT64: d.sum += double(uint64_t(value)); break;
    default: break;
  }
}

template <typename Value>
bool each(Value &&value, Digest &d) {
  using simdjson::ondemand::json_type;
  d.nodes++;
  json_type type;
  if (value.type().get(type) != simdjson::SUCCESS) return false;
  switch (type) {
    case json_type::array: {
      simdjson::ondemand::array items;
      if (value.get_array().get(items) != simdjson::SUCCESS) return false;
      for (auto item : items) {
        simdjson::ondemand::value inner;
        if (item.get(inner) != simdjson::SUCCESS || !each(inner, d)) return false;
      }
      return true;
    }
    case json_type::object: {
      simdjson::ondemand::object members;
      if (value.get_object().get(members) != simdjson::SUCCESS) return false;
      for (auto member : members) {
        std::string_view key;
        simdjson::ondemand::value inner;
        if (member.unescaped_key().get(key) != simdjson::SUCCESS ||
            member.value().get(inner) != simdjson::SUCCESS)
          return false;
        d.text += key.size();
        if (!each(inner, d)) return false;
      }
      return true;
    }
    case json_type::string: {
      std::string_view text;
      if (value.get_string().get(text) != simdjson::SUCCESS) return false;
      d.text += text.size();
      return true;
    }
    case json_type::number: {
      double number;
      if (value.get_double().get(number) != simdjson::SUCCESS) return false;
      d.sum += number;
      return true;
    }
    case json_type::boolean: {
      bool truth;
      return value.get_bool().get(truth) == simdjson::SUCCESS;
    }
    default: {
      bool null;
      return value.is_null().get(null) == simdjson::SUCCESS && null;
    }
  }
}
}  // namespace

extern "C" {
bool pjr_yyjson_walked(const uint8_t *input, size_t len, Digest *used) {
  yyjson_doc *doc = yyjson_read(reinterpret_cast<const char *>(input), len, 0);
  if (doc == nullptr) return false;
  walk(yyjson_doc_get_root(doc), *used);
  yyjson_doc_free(doc);
  return true;
}

bool pjr_simdjson_walked(const uint8_t *input, size_t len, Digest *used) {
  thread_local simdjson::dom::parser parser;
  simdjson::dom::element root;
  if (parser.parse(input, len, true).get(root) != simdjson::SUCCESS) return false;
  walk(root, *used);
  return true;
}

// The same with no document in between, by its On-Demand reader, from a padded copy as `pjr_simdjson_get`.
bool pjr_simdjson_gather(const uint8_t *input, size_t len, Digest *used) {
  thread_local simdjson::ondemand::parser parser;
  simdjson::padded_string padded(reinterpret_cast<const char *>(input), len);
  simdjson::ondemand::document doc;
  bool scalar;
  if (parser.iterate(padded).get(doc) != simdjson::SUCCESS ||
      doc.is_scalar().get(scalar) != simdjson::SUCCESS)
    return false;
  if (scalar) return each(doc, *used) && doc.at_end();
  simdjson::ondemand::value root;
  return doc.get_value().get(root) == simdjson::SUCCESS && each(root, *used) && doc.at_end();
}
}  // extern "C"
