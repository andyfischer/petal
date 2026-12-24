// petal.hpp — header-only C++20 wrapper over petal_bridge.h.
//
// Error policy: every failing operation throws petal::Error (which carries the
// status code, phase and per-diagnostic file/line/column). There is no
// expected-style variant; a frame loop wraps run()/reload() in try/catch.
//
// Ownership: petal::Vm owns the pb_vm (move-only RAII). petal::Value /
// petal::Values are non-owning views into bridge memory whose lifetime ends
// at the next run()/call()/load*()/reload*()/clear_views() on the same Vm —
// copy out what you need to keep. petal::Builder owns a pb_builder.
//
//   petal::Vm vm;
//   vm.native("raycast", petal::fx::ReadsHostData, [&](petal::Call& c) {
//       auto hit = world.raycast(c[0].x(), c[0].y(), c[0].z(), ...);  // a vec3 arg
//       c.result().map([&](petal::BuilderRef m) { m.field("dist", hit.dist); });
//   });
//   vm.emitter("spawn", "scene");           // spawn(...) -> "scene" buffer
//   vm.load_file("game.ptl");
//   vm.begin_frame(dt, frame, t);
//   vm.run();
//   for (petal::Value cmd : vm.drain("scene")) { cmd.tag(); cmd[0]; ... }
//   for (const pb_draw_cmd& d : vm.drain_draw()) { ... }
#pragma once

#include "petal_bridge.h"

#include <bit>
#include <concepts>
#include <cstdint>
#include <cstring>
#include <functional>
#include <optional>
#include <span>
#include <stdexcept>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace petal {

// ─── Errors ─────────────────────────────────────────────────────────────────

struct ErrorItem {
    std::string message;
    std::string file;
    uint32_t line = 0;    // 1-based; 0 = unknown
    uint32_t column = 0;  // 1-based; 0 = unknown
};

class Error : public std::runtime_error {
public:
    Error(pb_status code, std::string message, std::string phase = {}, std::vector<ErrorItem> items = {})
        : std::runtime_error(std::move(message)), code_(code), phase_(std::move(phase)), items_(std::move(items)) {}

    pb_status code() const noexcept { return code_; }
    // "lex", "parse", "module", "compile", "lower", "runtime" or "".
    const std::string& phase() const noexcept { return phase_; }
    const std::vector<ErrorItem>& items() const noexcept { return items_; }
    // Position of the first diagnostic (empty / 0 when unknown).
    std::string file() const { return items_.empty() ? std::string{} : items_[0].file; }
    uint32_t line() const noexcept { return items_.empty() ? 0 : items_[0].line; }
    uint32_t column() const noexcept { return items_.empty() ? 0 : items_[0].column; }

    bool is_compile_error() const noexcept { return code_ == PB_ERR_COMPILE; }
    bool is_runtime_error() const noexcept { return code_ == PB_ERR_RUNTIME; }

    // Build from a VM's last error (falls back to the status name).
    static Error from_vm(const pb_vm* vm, pb_status code) {
        const pb_error* e = vm ? pb_vm_last_error(vm) : nullptr;
        if (!e) return Error(code, pb_status_name(code));
        std::vector<ErrorItem> items;
        items.reserve(e->item_count);
        for (size_t i = 0; i < e->item_count; ++i) {
            const pb_error_item& it = e->items[i];
            items.push_back({it.message ? it.message : "", it.file ? it.file : "", it.line, it.column});
        }
        return Error(e->code, e->message ? e->message : "", e->phase ? e->phase : "", std::move(items));
    }

private:
    pb_status code_;
    std::string phase_;
    std::vector<ErrorItem> items_;
};

namespace detail {
inline void check(const pb_vm* vm, pb_status st) {
    if (st != PB_OK) throw Error::from_vm(vm, st);
}
}  // namespace detail

// ─── Native effect flags ────────────────────────────────────────────────────

namespace fx {
inline constexpr uint32_t Pure = PB_FX_PURE;
inline constexpr uint32_t Probe = PB_FX_PROBE;
// Only emitters (Vm::emitter) push into an output buffer; a callback that
// queues work on the host is fx::Effect, not fx::Emits.
inline constexpr uint32_t Emits = PB_FX_EMITS;
inline constexpr uint32_t Effect = PB_FX_EFFECT;
// Deprecated, no effect: Petal no longer has pending values.
inline constexpr uint32_t PendingEffectful = PB_FX_PENDING_EFFECTFUL;
inline constexpr uint32_t PendingAllow = PB_FX_PENDING_ALLOW;
// A constant function of its arguments, reading no host state of any kind.
// Opt-in and never implied by Pure; a wrong Const is a stale value forever.
inline constexpr uint32_t Const = PB_FX_CONST;
// With Effect: the effect stays inside the Petal execution, so direct
// manipulation's speculative runs may call it. Never for host state.
inline constexpr uint32_t Contained = PB_FX_CONTAINED;
// Direct manipulation may not move the result through the arguments.
inline constexpr uint32_t NoFeedback = PB_FX_NO_FEEDBACK;
inline constexpr uint32_t ReadsPointer = PB_FX_READS_POINTER;
inline constexpr uint32_t ReadsKeyboard = PB_FX_READS_KEYBOARD;
inline constexpr uint32_t ReadsClock = PB_FX_READS_CLOCK;
inline constexpr uint32_t ReadsViewport = PB_FX_READS_VIEWPORT;
inline constexpr uint32_t ReadsHostData = PB_FX_READS_HOST_DATA;
// Deprecated: Petal no longer has a resource-table input.
inline constexpr uint32_t ReadsResources = PB_FX_READS_RESOURCES;
inline constexpr uint32_t ReadsRng = PB_FX_READS_RNG;
inline constexpr uint32_t ReadsBindings = PB_FX_READS_BINDINGS;
inline constexpr uint32_t ReadsPhysics = PB_FX_READS_PHYSICS;
inline constexpr uint32_t ReadsNet = PB_FX_READS_NET;
// The frame's camera, revised by a fingerprint (Vm::set_class_revision).
inline constexpr uint32_t ReadsCamera = PB_FX_READS_CAMERA;
// The kinds of engine native (see petal_bridge.h): a declare is an emitter
// (emitter_fx), a command is re-issued on replay, a query is valid while its
// class's revision holds (note_class_changed).
inline constexpr uint32_t Declare = PB_FX_DECLARE;
inline constexpr uint32_t Command = PB_FX_COMMAND;
inline constexpr uint32_t Query = PB_FX_READS_PHYSICS;
inline constexpr uint32_t Ticks = PB_FX_TICKS;
inline constexpr uint32_t Keyed = PB_FX_KEYED;
// Vm::checked_emitter: push the callback's result instead of the arguments.
inline constexpr uint32_t EmitResult = PB_FX_EMIT_RESULT;
}  // namespace fx

// ─── Value views ────────────────────────────────────────────────────────────

// A non-owning view of a decoded Petal value. A default/missing Value is nil,
// so lookups chain safely: v["pos"]["x"].number().
class Value {
public:
    Value() = default;
    explicit Value(const pb_value* v) : v_(v) {}

    const pb_value* raw() const noexcept { return v_; }
    pb_kind kind() const noexcept { return v_ ? static_cast<pb_kind>(v_->kind) : PB_NIL; }

    bool is_nil() const noexcept { return kind() == PB_NIL; }
    bool is_bool() const noexcept { return kind() == PB_BOOL; }
    bool is_int() const noexcept { return kind() == PB_INT; }
    bool is_float() const noexcept { return kind() == PB_FLOAT; }
    bool is_number() const noexcept { return pb_value_is_number(v_); }
    bool is_vec2() const noexcept { return kind() == PB_VEC2; }
    bool is_vec3() const noexcept { return kind() == PB_VEC3; }
    bool is_string() const noexcept { return kind() == PB_STRING; }
    bool is_list() const noexcept { return kind() == PB_LIST; }
    bool is_map() const noexcept { return kind() == PB_MAP; }
    // A `map` value (Map()): children alternate key, value.
    bool is_dict() const noexcept { return kind() == PB_DICT; }
    bool is_enum() const noexcept { return kind() == PB_ENUM; }
    bool is_symbol() const noexcept { return kind() == PB_SYMBOL; }
    bool is_handle() const noexcept { return kind() == PB_HANDLE; }

    // INT/FLOAT/BOOL as a double, else `fallback`.
    double number(double fallback = 0.0) const noexcept { return pb_value_num(v_, fallback); }
    // INT/FLOAT/BOOL as an integer (floats truncate), else `fallback`.
    int64_t integer(int64_t fallback = 0) const noexcept { return is_number() ? v_->integer : fallback; }
    // Truthiness of BOOL (and nonzero numbers); false for everything else.
    bool boolean(bool fallback = false) const noexcept { return is_number() ? v_->integer != 0 : fallback; }
    // VEC2/VEC3 components (number = x, y = y, z = z); 0 otherwise, and z()
    // is 0 for a VEC2.
    double x() const noexcept { return (is_vec2() || is_vec3()) ? v_->number : 0.0; }
    double y() const noexcept { return (is_vec2() || is_vec3()) ? v_->y : 0.0; }
    double z() const noexcept { return is_vec3() ? v_->z : 0.0; }
    // A HANDLE's address and class index (0 for anything else).
    uint32_t slot() const noexcept { return is_handle() ? uint32_t(v_->integer) : 0; }
    uint32_t serial() const noexcept { return is_handle() ? uint32_t(v_->count) : 0; }
    uint32_t handle_class() const noexcept { return is_handle() ? uint32_t(v_->number) : 0; }

    // STRING text, ENUM tag, SYMBOL name, MAP class name, HANDLE class, OTHER type name.
    std::string_view str() const noexcept {
        return (v_ && v_->str) ? std::string_view(v_->str, v_->str_len) : std::string_view{};
    }
    std::string string() const { return std::string(str()); }
    // ENUM variant tag ("" if not an enum). The full tag: an enum an imported
    // module declares carries the module ("./config::Kind.park").
    std::string_view tag() const noexcept { return is_enum() ? str() : std::string_view{}; }
    // The tag as a script prints it, without the module ("Kind.park").
    std::string_view tag_display() const noexcept { return tag_display_of(tag()); }
    // `tag` (or a class name) past its module part, if it has one.
    static std::string_view tag_display_of(std::string_view tag) noexcept {
        size_t at = tag.rfind("::");
        return at == std::string_view::npos ? tag : tag.substr(at + 2);
    }
    // Field name when this value is a map entry.
    std::string_view key() const noexcept {
        return (v_ && v_->key) ? std::string_view(v_->key, v_->key_len) : std::string_view{};
    }
    // A MAP's record shape id (what a Plan keys on); 0 for anything else.
    uint64_t shape() const noexcept { return is_map() ? uint64_t(v_->integer) : 0; }
    // A MAP made by a templated literal: its template (see pb_template), else
    // nullptr. template_id() is its id, or 0.
    const pb_template* record_template() const noexcept { return is_map() ? v_->tmpl : nullptr; }
    uint64_t template_id() const noexcept { return record_template() ? record_template()->id : 0; }

    // Children of LIST / MAP / ENUM.
    size_t size() const noexcept { return (is_list() || is_map() || is_enum()) ? v_->count : 0; }
    bool empty() const noexcept { return size() == 0; }
    Value operator[](size_t i) const noexcept { return Value(pb_value_at(v_, i)); }
    Value operator[](std::string_view field) const noexcept { return get(field); }
    Value get(std::string_view field) const noexcept {
        if (!is_map()) return Value();
        for (uint32_t i = 0; i < v_->count; ++i) {
            const pb_value* f = &v_->items[i];
            if (std::string_view(f->key, f->key_len) == field) return Value(f);
        }
        return Value();
    }
    bool has(std::string_view field) const noexcept { return get(field).raw() != nullptr; }
    // Numeric field of a map, or `fallback`. On a VEC2/VEC3, "x"/"y" (and "z"
    // on a VEC3) read the components, as `.x/.y/.z` do in a script, so host
    // code reading {x, y, z} records keeps working when scripts pass vectors.
    // get()/operator[] stay map-only: a vector component has no pb_value node.
    double num(std::string_view field, double fallback = 0.0) const noexcept {
        if (is_vec2() || is_vec3()) {
            if (field == "x") return x();
            if (field == "y") return y();
            if (field == "z" && is_vec3()) return z();
            return fallback;
        }
        return get(field).number(fallback);
    }

    class iterator {
    public:
        using value_type = Value;
        using difference_type = std::ptrdiff_t;
        iterator() = default;
        explicit iterator(const pb_value* p) : p_(p) {}
        Value operator*() const noexcept { return Value(p_); }
        iterator& operator++() noexcept { ++p_; return *this; }
        iterator operator++(int) noexcept { auto t = *this; ++p_; return t; }
        bool operator==(const iterator&) const = default;
    private:
        const pb_value* p_ = nullptr;
    };
    iterator begin() const noexcept { return iterator(v_ ? v_->items : nullptr); }
    iterator end() const noexcept { return iterator(v_ && v_->items ? v_->items + v_->count : nullptr); }

private:
    const pb_value* v_ = nullptr;
};

// A contiguous run of root values (a drained buffer).
class Values {
public:
    Values() = default;
    explicit Values(pb_values v) : v_(v) {}
    size_t size() const noexcept { return v_.count; }
    bool empty() const noexcept { return v_.count == 0; }
    Value operator[](size_t i) const noexcept { return i < v_.count ? Value(&v_.items[i]) : Value(); }
    Value back() const noexcept { return empty() ? Value() : (*this)[size() - 1]; }
    Value::iterator begin() const noexcept { return Value::iterator(v_.items); }
    Value::iterator end() const noexcept { return Value::iterator(v_.items ? v_.items + v_.count : nullptr); }

private:
    pb_values v_{nullptr, 0};
};

// ─── Option plans ───────────────────────────────────────────────────────────

// Reads an options record by position, checking its field names once per
// record shape (pb_plan). Make one per native, with the options it reads:
//
//   enum { SHAPE, SIZE, MASS, POS };
//   petal::Plan body_opts("shape, size, mass, pos");
//   auto o = body_opts.bind(call[1]);
//   if (!o.ok()) throw std::runtime_error("unknown option " + std::string(o.unknown().key()));
//   double mass = o[MASS].number(1.0);
//
// Not thread-safe; the bound options are valid until the next bind on the
// same plan (and while the record's view is).
class Plan {
public:
    explicit Plan(const std::string& options) : p_(pb_plan_new(options.c_str())) {
        if (!p_) throw Error(PB_ERR_INVALID_ARG, "petal::Plan: malformed option list: " + options);
        slots_.resize(pb_plan_count(p_));
    }
    ~Plan() { pb_plan_free(p_); }
    Plan(Plan&& o) noexcept : p_(std::exchange(o.p_, nullptr)), slots_(std::move(o.slots_)) {}
    Plan& operator=(Plan&& o) noexcept {
        if (this != &o) { pb_plan_free(p_); p_ = std::exchange(o.p_, nullptr); slots_ = std::move(o.slots_); }
        return *this;
    }
    Plan(const Plan&) = delete;
    Plan& operator=(const Plan&) = delete;

    pb_plan* raw() const noexcept { return p_; }
    size_t size() const noexcept { return slots_.size(); }
    std::string_view name(size_t i) const noexcept {
        const char* n = pb_plan_name(p_, i);
        return n ? std::string_view(n) : std::string_view{};
    }
    // The position of option `name`, or size() if it is not one.
    size_t index(std::string_view name) const noexcept {
        for (size_t i = 0; i < size(); ++i) if (this->name(i) == name) return i;
        return size();
    }

    // One record's options, by position.
    class Options {
    public:
        // Every field is an option (or the record is nil).
        bool ok() const noexcept { return ok_; }
        // The first field that is not an option (nil when there is none, or
        // when the value was not a record at all).
        Value unknown() const noexcept { return Value(unknown_); }
        Value operator[](size_t i) const noexcept { return i < n_ ? Value(slots_[i]) : Value(); }
        size_t size() const noexcept { return n_; }
        const pb_value* const* data() const noexcept { return slots_; }

    private:
        friend class Plan;
        const pb_value* const* slots_ = nullptr;
        size_t n_ = 0;
        bool ok_ = true;
        const pb_value* unknown_ = nullptr;
    };

    Options bind(Value record) {
        Options o;
        o.ok_ = pb_plan_bind(p_, record.raw(), slots_.data(), &o.unknown_);
        o.slots_ = slots_.data();
        o.n_ = slots_.size();
        return o;
    }

private:
    pb_plan* p_;
    std::vector<const pb_value*> slots_;
};

// The options a keyed declaration was last given (pb_snapshot): update()
// says which changed since.
//
//   auto changed = entry.snap.update(o);   // o from Plan::bind
//   for (size_t i : changed) apply(i, o[i]);
class Snapshot {
public:
    Snapshot() : s_(pb_snapshot_new()) {
        if (!s_) throw Error(PB_ERR_PANIC, "pb_snapshot_new failed");
    }
    ~Snapshot() { pb_snapshot_free(s_); }
    Snapshot(Snapshot&& o) noexcept : s_(std::exchange(o.s_, nullptr)), words_(std::move(o.words_)) {}
    Snapshot& operator=(Snapshot&& o) noexcept {
        if (this != &o) { pb_snapshot_free(s_); s_ = std::exchange(o.s_, nullptr); words_ = std::move(o.words_); }
        return *this;
    }
    Snapshot(const Snapshot&) = delete;
    Snapshot& operator=(const Snapshot&) = delete;

    pb_snapshot* raw() const noexcept { return s_; }
    void clear() { pb_snapshot_clear(s_); }

    // The options that changed: iterate for their positions. Valid until the
    // next update of the same snapshot.
    class Changed {
    public:
        bool any() const noexcept { return any_; }
        bool operator[](size_t i) const noexcept { return i / 64 < n_ && ((w_[i / 64] >> (i % 64)) & 1); }

        class iterator {
        public:
            using value_type = size_t;
            using difference_type = std::ptrdiff_t;
            iterator() = default;
            iterator(const uint64_t* w, size_t n, size_t word) : w_(w), n_(n), word_(word) { settle(); }
            size_t operator*() const noexcept { return word_ * 64 + size_t(std::countr_zero(bits_)); }
            iterator& operator++() noexcept { bits_ &= bits_ - 1; if (!bits_) { ++word_; settle(); } return *this; }
            iterator operator++(int) noexcept { auto t = *this; ++*this; return t; }
            bool operator==(const iterator& o) const noexcept { return word_ == o.word_ && bits_ == o.bits_; }

        private:
            void settle() noexcept {
                while (word_ < n_ && !(bits_ = w_[word_])) ++word_;
                if (word_ >= n_) { word_ = n_; bits_ = 0; }
            }
            const uint64_t* w_ = nullptr;
            size_t n_ = 0, word_ = 0;
            uint64_t bits_ = 0;
        };
        iterator begin() const noexcept { return iterator(w_, n_, 0); }
        iterator end() const noexcept { return iterator(w_, n_, n_); }

    private:
        friend class Snapshot;
        const uint64_t* w_ = nullptr;
        size_t n_ = 0;
        bool any_ = false;
    };

    // Compare with the values held, hold these, and say which differ.
    Changed update(const Plan::Options& o) { return update(o.data(), o.size()); }
    Changed update(const pb_value* const* values, size_t n) {
        words_.resize((n + 63) / 64);
        Changed c;
        c.any_ = pb_snapshot_update(s_, values, n, words_.data());
        c.w_ = words_.data();
        c.n_ = words_.size();
        return c;
    }
    // The same for options bound from `record`: with the template of the
    // record last given, only the holes are compared.
    Changed update(const Value& record, const Plan::Options& o) { return update(record.raw(), o.data(), o.size()); }
    Changed update(const pb_value* record, const pb_value* const* values, size_t n) {
        words_.resize((n + 63) / 64);
        Changed c;
        c.any_ = pb_snapshot_update_record(s_, record, values, n, words_.data());
        c.w_ = words_.data();
        c.n_ = words_.size();
        return c;
    }

private:
    pb_snapshot* s_;
    std::vector<uint64_t> words_;
};

// ─── Builders ───────────────────────────────────────────────────────────────

// Non-owning fluent interface over a pb_builder. Each value method appends
// one value to the innermost open container (or to the roots).
class BuilderRef {
public:
    explicit BuilderRef(pb_builder* b) : b_(b) {}
    pb_builder* raw() const noexcept { return b_; }

    BuilderRef& nil() { pb_builder_nil(b_); return *this; }
    BuilderRef& value(bool v) { pb_builder_bool(b_, v); return *this; }
    BuilderRef& value(int v) { pb_builder_int(b_, v); return *this; }
    BuilderRef& value(int64_t v) { pb_builder_int(b_, v); return *this; }
    BuilderRef& value(double v) { pb_builder_float(b_, v); return *this; }
    BuilderRef& value(float v) { pb_builder_float(b_, v); return *this; }
    BuilderRef& value(std::string_view s) { pb_builder_string(b_, s.data(), s.size()); return *this; }
    BuilderRef& value(const char* s) { return value(std::string_view(s)); }
    BuilderRef& value(const std::string& s) { return value(std::string_view(s)); }
    BuilderRef& vec2(double x, double y) { pb_builder_vec2(b_, x, y); return *this; }
    BuilderRef& vec3(double x, double y, double z) { pb_builder_vec3(b_, x, y, z); return *this; }
    BuilderRef& symbol(const std::string& name) { pb_builder_symbol(b_, name.c_str()); return *this; }
    // A handle of a class from Vm::handle_class.
    BuilderRef& handle(uint32_t class_index, uint32_t slot, uint32_t serial) {
        pb_builder_handle(b_, class_index, slot, serial);
        return *this;
    }
    BuilderRef& floats(std::span<const double> v) { pb_builder_floats(b_, v.data(), v.size()); return *this; }

    BuilderRef& begin_list() { pb_builder_begin_list(b_); return *this; }
    BuilderRef& end_list() { pb_builder_end_list(b_); return *this; }
    BuilderRef& begin_map() { pb_builder_begin_map(b_); return *this; }
    BuilderRef& end_map() { pb_builder_end_map(b_); return *this; }
    BuilderRef& begin_dict() { pb_builder_begin_dict(b_); return *this; }
    BuilderRef& end_dict() { pb_builder_end_dict(b_); return *this; }
    BuilderRef& begin_enum(const std::string& tag) { pb_builder_begin_enum(b_, tag.c_str()); return *this; }
    BuilderRef& end_enum() { pb_builder_end_enum(b_); return *this; }
    BuilderRef& key(const std::string& k) { pb_builder_key(b_, k.c_str()); return *this; }

    // Scoped forms: the callback fills the container.
    template <class F> BuilderRef& list(F&& fill) { begin_list(); fill(*this); return end_list(); }
    template <class F> BuilderRef& map(F&& fill) { begin_map(); fill(*this); return end_map(); }
    template <class F> BuilderRef& dict(F&& fill) { begin_dict(); fill(*this); return end_dict(); }
    template <class F> BuilderRef& enum_(const std::string& tag, F&& fill) {
        begin_enum(tag); fill(*this); return end_enum();
    }
    // key(k) + value(v), inside a map.
    template <class T> BuilderRef& field(const std::string& k, T&& v) { key(k); return value(std::forward<T>(v)); }

    size_t root_count() const noexcept { return pb_builder_root_count(b_); }
    void clear() { pb_builder_clear(b_); }

private:
    pb_builder* b_;
};

// Owning builder.
class Builder : public BuilderRef {
public:
    Builder() : BuilderRef(pb_builder_new()) {
        if (!raw()) throw Error(PB_ERR_PANIC, "pb_builder_new failed");
    }
    ~Builder() { pb_builder_free(raw()); }
    Builder(const Builder&) = delete;
    Builder& operator=(const Builder&) = delete;
};

// ─── Host natives ───────────────────────────────────────────────────────────

// One in-flight native call. Arguments are views valid during the callback.
class Call {
public:
    explicit Call(pb_call* c) : c_(c) {}
    std::string_view name() const noexcept { return pb_call_name(c_); }
    size_t size() const noexcept { return pb_call_arg_count(c_); }
    Value arg(size_t i) const noexcept { return Value(pb_call_arg(c_, i)); }
    Value operator[](size_t i) const noexcept { return arg(i); }
    // Build at most one value here; leave it empty to return nil.
    BuilderRef result() const noexcept { return BuilderRef(pb_call_result(c_)); }
    // Where the script call is written (see pb_call_location); line 0 when
    // the call has no source position.
    struct Location {
        std::string file;
        uint32_t line = 0;
        uint32_t column = 0;
    };
    Location location() const {
        Location loc;
        const char* file = nullptr;
        if (pb_call_location(c_, &file, &loc.line, &loc.column) && file) loc.file = file;
        return loc;
    }
    // The call's implicit key (see pb_call_key), or nothing where it has none.
    std::optional<uint64_t> key() const noexcept {
        uint64_t k = 0;
        if (pb_call_key(c_, &k)) return k;
        return std::nullopt;
    }
    // This call changed a revisioned class of host data (fx::ReadsPhysics,
    // fx::ReadsNet) during the run (see pb_call_note_class_changed).
    bool note_class_changed(uint32_t reads) const noexcept { return pb_call_note_class_changed(c_, reads); }
    // This call set the revision of a revisioned class (fx::ReadsCamera) to
    // `revision` (see pb_call_set_class_revision). Whether it moved.
    bool set_class_revision(uint32_t reads, uint64_t revision) const noexcept {
        return pb_call_set_class_revision(c_, reads, revision);
    }
    // Record an expectation of the host's own (see pb_call_expect).
    void expect(bool ok, const std::string& message, const char* check = nullptr) const {
        pb_call_expect(c_, ok, check, message.c_str());
    }
    // Stop the test this call runs in once the native returns (see
    // pb_call_suspend). False where nothing can resume the call: the script
    // call then fails with the reason when the native returns, so return.
    bool suspend() const noexcept { return pb_call_suspend(c_) == 0; }
    bool can_suspend() const noexcept { return pb_call_can_suspend(c_); }
    pb_call* raw() const noexcept { return c_; }

private:
    pb_call* c_;
};

// A native body. Throw (any std::exception) to fail the script call.
using NativeFn = std::function<void(Call&)>;

struct ReloadResult {
    uint32_t state_preserved = 0;
    uint32_t state_dropped = 0;
    // How the reload was carried out: PB_RELOAD_UNCHANGED, _RELOCATED (layout
    // only), _PATCHED (values written in place) or _RECOMPILED.
    pb_reload_kind kind = PB_RELOAD_RECOMPILED;
};

// ─── Input scenarios ────────────────────────────────────────────────────────

// petal-ui's JSON input replay (events keyed by frame). Owning, move-only,
// independent of any Vm. Replay with Vm::apply_scenario(sc, frame) before
// begin_frame for that frame.
class Scenario {
public:
    Scenario() : s_(pb_scenario_new()) {
        if (!s_) throw Error(PB_ERR_PANIC, "pb_scenario_new failed");
    }
    ~Scenario() { if (s_) pb_scenario_free(s_); }
    Scenario(Scenario&& o) noexcept : s_(std::exchange(o.s_, nullptr)) {}
    Scenario& operator=(Scenario&& o) noexcept {
        if (this != &o) { if (s_) pb_scenario_free(s_); s_ = std::exchange(o.s_, nullptr); }
        return *this;
    }
    Scenario(const Scenario&) = delete;
    Scenario& operator=(const Scenario&) = delete;

    // Throw petal::Error (PB_ERR_INVALID_ARG / PB_ERR_IO) on a bad scenario.
    static Scenario from_json(const std::string& json) {
        Scenario sc;
        sc.check(pb_scenario_load_json(sc.s_, json.c_str()));
        return sc;
    }
    static Scenario from_file(const std::string& path) {
        Scenario sc;
        sc.check(pb_scenario_load_file(sc.s_, path.c_str()));
        return sc;
    }
    // Deterministic pseudo-random clicks/keys/text over `frames` frames.
    static Scenario monkey(uint64_t seed, size_t frames, int32_t width, int32_t height) {
        Scenario sc;
        sc.check(pb_scenario_monkey(sc.s_, seed, frames, width, height));
        return sc;
    }

    pb_scenario* raw() const noexcept { return s_; }
    size_t event_count() const noexcept { return pb_scenario_event_count(s_); }
    // One past the frame of the last event (0 = no events).
    size_t end_frame() const noexcept { return pb_scenario_end_frame(s_); }
    // The "frames" field, if present.
    std::optional<size_t> frames() const noexcept {
        size_t n = 0;
        if (pb_scenario_frames(s_, &n)) return n;
        return std::nullopt;
    }
    // The "size" field (width, height), if present.
    std::optional<std::pair<int32_t, int32_t>> size() const noexcept {
        int32_t w = 0, h = 0;
        if (pb_scenario_size(s_, &w, &h)) return std::pair{w, h};
        return std::nullopt;
    }
    std::string to_json() const {
        const char* j = pb_scenario_to_json(s_);
        return j ? j : "";
    }

private:
    void check(pb_status st) const {
        if (st == PB_OK) return;
        const char* e = pb_scenario_error(s_);
        throw Error(st, e ? e : pb_status_name(st));
    }

    pb_scenario* s_;
};

// Petal source text as a configuration file: read every top-level binding
// and change values where they are written, keeping the rest of the text
// (petal_bridge.h, "Source text"). Owning, move-only, independent of any Vm.
class Source {
public:
    explicit Source(const std::string& text) : s_(pb_source_new(text.c_str())) {
        if (!s_) throw Error(PB_ERR_PANIC, "pb_source_new failed");
    }
    ~Source() { if (s_) pb_source_free(s_); }
    Source(Source&& o) noexcept : s_(std::exchange(o.s_, nullptr)) {}
    Source& operator=(Source&& o) noexcept {
        if (this != &o) { if (s_) pb_source_free(s_); s_ = std::exchange(o.s_, nullptr); }
        return *this;
    }
    Source(const Source&) = delete;
    Source& operator=(const Source&) = delete;

    pb_source* raw() const noexcept { return s_; }
    std::string text() const { const char* t = pb_source_text(s_); return t ? t : ""; }
    // Every top-level binding as JSON (see pb_source_bindings_json); nullopt
    // when the text does not parse (error() says why).
    std::optional<std::string> bindings_json() {
        const char* j = pb_source_bindings_json(s_);
        return j ? std::optional<std::string>(j) : std::nullopt;
    }
    // The expression at `path` as written, e.g. expr("POST.tint") == "#ff2e88".
    std::optional<std::string> expr(const std::string& path) {
        const char* t = pb_source_expr(s_, path.c_str());
        return t ? std::optional<std::string>(t) : std::nullopt;
    }
    // Make the expression at `path` read `value` (one Petal expression).
    // False, with error(), when the path names nothing or the value is
    // malformed; the text is then unchanged.
    bool set(const std::string& path, const std::string& value) {
        return pb_source_set(s_, path.c_str(), value.c_str()) == PB_OK;
    }
    // The value edits: `value_json` is a value in the bindings_json() format
    // ({"int": 3}, {"rec": {...}}, {"color": "#ff2e88"}, ...). Only what
    // differs is rewritten and new text is formatted like what is already
    // there (pb_source_set_value and friends in petal_bridge.h). False, with
    // error(), when the edit cannot be made; the text is then unchanged.
    //
    // Make the value at `path` read as `value_json`.
    bool set_value(const std::string& path, const std::string& value_json) {
        return pb_source_set_value(s_, path.c_str(), value_json.c_str()) == PB_OK;
    }
    // Set the setting `name` (`let NAME = tunable(v, ...)`): only `v` changes
    // (pb_source_set_setting). False, with error() saying why, when `name` is
    // not a setting or the value cannot be written.
    bool set_setting(const std::string& name, const std::string& value_json) {
        return pb_source_set_setting(s_, name.c_str(), value_json.c_str()) == PB_OK;
    }
    // Insert so that `path` names the new value: a list index ("xs[0]"), or a
    // record field ("POST.bloom"), placed before the field `before` or last.
    bool insert(const std::string& path, const std::string& value_json, const std::string& before = {}) {
        return pb_source_insert(s_, path.c_str(), value_json.c_str(), before.empty() ? nullptr : before.c_str()) == PB_OK;
    }
    // Append to the list at `path`.
    bool append(const std::string& path, const std::string& value_json) {
        return pb_source_append(s_, path.c_str(), value_json.c_str()) == PB_OK;
    }
    // Remove the list element, record field, attribute or child element at
    // `path` (see pb_source_remove).
    bool remove(const std::string& path) { return pb_source_remove(s_, path.c_str()) == PB_OK; }
    bool move(const std::string& from, const std::string& to) {
        return pb_source_move(s_, from.c_str(), to.c_str()) == PB_OK;
    }
    // Why the last call that can fail did ("" if it did not).
    std::string error() const { const char* e = pb_source_error(s_); return e ? e : ""; }

private:
    pb_source* s_;
};

// ─── The VM ─────────────────────────────────────────────────────────────────

class Vm {
public:
    Vm() : vm_(pb_vm_create()) {
        if (!vm_) throw Error(PB_ERR_PANIC, "pb_vm_create failed");
        if (!pb_abi_check(sizeof(pb_value), sizeof(pb_draw_cmd), sizeof(pb_error))) {
            pb_vm_destroy(vm_);
            throw Error(PB_ERR_INVALID_ARG, "petal_bridge.h does not match the linked petal-bridge library");
        }
    }
    ~Vm() { if (vm_) pb_vm_destroy(vm_); }
    Vm(Vm&& o) noexcept : vm_(std::exchange(o.vm_, nullptr)) {}
    Vm& operator=(Vm&& o) noexcept {
        if (this != &o) { if (vm_) pb_vm_destroy(vm_); vm_ = std::exchange(o.vm_, nullptr); }
        return *this;
    }
    Vm(const Vm&) = delete;
    Vm& operator=(const Vm&) = delete;

    pb_vm* raw() const noexcept { return vm_; }

    // ── Modules ──
    void set_echo(bool on) { check(pb_vm_set_echo(vm_, on)); }
    void add_module_path(const std::string& dir) { check(pb_vm_add_module_path(vm_, dir.c_str())); }
    void register_module(const std::string& name, const std::string& source) {
        check(pb_vm_register_module(vm_, name.c_str(), source.c_str()));
    }
    // Returns the package name (e.g. "bloom").
    std::string add_package(const std::string& root) {
        const char* name = nullptr;
        check(pb_vm_add_package(vm_, root.c_str(), &name));
        return name ? name : "";
    }
    // Register a package from memory: {package-relative module name, source}
    // pairs ({"petal.toml", manifest} may ride along as the package manifest). An interface package (one that declares `native fn`s) goes in
    // after the natives it declares.
    void register_package(const std::string& name,
                          const std::vector<std::pair<std::string, std::string>>& modules) {
        std::vector<const char*> names, sources;
        names.reserve(modules.size());
        sources.reserve(modules.size());
        for (const auto& m : modules) {
            names.push_back(m.first.c_str());
            sources.push_back(m.second.c_str());
        }
        check(pb_vm_register_package(vm_, name.c_str(), names.data(), sources.data(),
                                     modules.size()));
    }
    // "" when the VM's natives and the named interface packages agree, else
    // what differs. Does not throw on a mismatch.
    std::string verify_interface(const std::vector<std::string>& packages) {
        std::vector<const char*> names;
        names.reserve(packages.size());
        for (const auto& p : packages) names.push_back(p.c_str());
        const char* report = nullptr;
        pb_status st = pb_vm_verify_interface(vm_, names.data(), names.size(), &report);
        if (st != PB_OK && st != PB_ERR_NOT_FOUND) check(st);
        return report ? report : "";
    }
    // Announce a host interface this VM provides, for packages whose
    // petal.toml says `[requires] name = ">=…"`.
    void provides(const std::string& name, const std::string& version) {
        check(pb_vm_provides(vm_, name.c_str(), version.c_str()));
    }
    // The same, at the version of a registered package's manifest.
    void provides_package(const std::string& name) {
        check(pb_vm_provides_package(vm_, name.c_str()));
    }
    void set_check_only(bool on) { check(pb_vm_set_check_only(vm_, on)); }
    // Where `import ./x` resolves for a program loaded from a string; "" for
    // registered modules only.
    void set_inline_import_dir(const std::string& dir) {
        check(pb_vm_set_inline_import_dir(vm_, dir.empty() ? nullptr : dir.c_str()));
    }
    // Compile as if the file at `path` held `source`: imports that resolve to
    // that file read this text instead of the one on disk (not the entry
    // file: use load_source / reload_source for that).
    void override_file(const std::string& path, const std::string& source) {
        check(pb_vm_override_file(vm_, path.c_str(), source.c_str()));
    }

    // ── Host natives (register before the load that uses them) ──
    void native(const std::string& name, uint32_t effects, NativeFn fn) {
        auto* boxed = new NativeFn(std::move(fn));
        // On failure the bridge frees `boxed` through free_native.
        check(pb_vm_register_native(vm_, name.c_str(), &Vm::invoke_native, boxed, &Vm::free_native, effects));
    }
    void native(const std::string& name, NativeFn fn) { native(name, fx::Pure, std::move(fn)); }
    // ── Handle classes (see pb_vm_register_handle_class) ──
    // Returns the class index for Builder::handle. `is_valid` and `describe`
    // must not call into this Vm; an exception from them counts as invalid
    // (or as no description).
    using HandleValid = std::function<bool(uint32_t slot, uint32_t serial)>;
    using HandleDescribe = std::function<std::string(uint32_t slot, uint32_t serial)>;
    uint32_t handle_class(const std::string& name, HandleValid is_valid, HandleDescribe describe = {}) {
        auto* boxed = new HandleFns{std::move(is_valid), std::move(describe)};
        uint32_t id = 0;
        const bool has_describe = bool(boxed->describe);
        // On failure the bridge frees `boxed` through free_handle_fns.
        check(pb_vm_register_handle_class(vm_, name.c_str(), &Vm::invoke_handle_valid,
                                          has_describe ? &Vm::invoke_handle_describe : nullptr, boxed,
                                          &Vm::free_handle_fns, &id));
        return id;
    }
    // name(args...) pushes tag(args...) into `buffer`; tag defaults to name.
    void emitter(const std::string& name, const std::string& buffer, const std::string& tag = {}) {
        check(pb_vm_register_emitter(vm_, name.c_str(), buffer.c_str(), tag.empty() ? nullptr : tag.c_str()));
    }
    // An emitter with extra effect flags: fx::Declare for a keyed
    // declaration the host reconciles.
    void emitter_fx(const std::string& name, const std::string& buffer, uint32_t effects,
                    const std::string& tag = {}) {
        check(pb_vm_register_emitter_fx(vm_, name.c_str(), buffer.c_str(), tag.empty() ? nullptr : tag.c_str(),
                                        effects));
    }
    // A checked emitter (see pb_vm_register_checked_emitter): `fn` runs in
    // the call and may throw (the error is reported at the script's call),
    // then name(args...) pushes tag(args...) into `buffer`, or with
    // fx::EmitResult tag(result) (nothing for a nil result). Replayed like an
    // emitter: a replay re-pushes without calling `fn`.
    //   vm.checked_emitter("draw_mesh", "scene", fx::Declare | fx::EmitResult,
    //                      [&](petal::Call& c) { c.result().value(make_draw(c)); });
    void checked_emitter(const std::string& name, const std::string& buffer, uint32_t effects, NativeFn fn,
                         const std::string& tag = {}) {
        auto* boxed = new NativeFn(std::move(fn));
        check(pb_vm_register_checked_emitter(vm_, name.c_str(), buffer.c_str(), tag.empty() ? nullptr : tag.c_str(),
                                             &Vm::invoke_native, boxed, &Vm::free_native, effects));
    }
    // Watch a host counter for a class (fx::ReadsPhysics, fx::ReadsNet,
    // fx::ReadsCamera, fx::ReadsHostData; see pb_vm_watch_class): the bridge
    // notes a change made by an fx::Effect / fx::Command native in its call,
    // and one made between runs before the next run. nullptr unwatches.
    // `counter` must outlive the watch.
    void watch_class(uint32_t reads, const uint64_t* counter) { check(pb_vm_watch_class(vm_, reads, counter)); }
    // The frame gate (see pb_vm_run_needed): why the next run is needed,
    // PB_RUN_NOT_NEEDED when running again would reproduce the last run. With
    // `binding`, the binding's name for PB_RUN_BINDING.
    pb_run_reason run_needed(std::string* binding = nullptr) {
        pb_run_reason why = PB_RUN_NOT_NEEDED;
        const char* name = nullptr;
        check(pb_vm_run_needed(vm_, &why, &name));
        if (binding) *binding = name ? name : "";
        return why;
    }
    void invalidate_run() { check(pb_vm_invalidate_run(vm_)); }
    // When the last run's clock answers stop holding; nullopt if it asked none.
    std::optional<double> next_deadline() {
        bool has = false;
        double t = 0;
        check(pb_vm_next_deadline(vm_, &has, &t));
        return has ? std::optional<double>(t) : std::nullopt;
    }
    bool last_run_read(const std::string& binding) {
        bool read = false;
        check(pb_vm_last_run_read(vm_, binding.c_str(), &read));
        return read;
    }
    // Why the last run did not settle; "" when it did.
    std::string unsettled_report() {
        const char* r = pb_vm_unsettled_report(vm_);
        return r ? r : "";
    }
    // Revisions for memoized scopes and the frame gate: host data changed, or
    // a revisioned class (fx::ReadsPhysics after a physics step).
    void note_host_data_changed() { check(pb_vm_note_host_data_changed(vm_)); }
    void note_class_changed(uint32_t reads) { check(pb_vm_note_class_changed(vm_, reads)); }
    void set_class_revision(uint32_t reads, uint64_t revision) {
        check(pb_vm_set_class_revision(vm_, reads, revision));
    }
    // Every function's dependency classes and why the ones that never replay
    // do not (see pb_vm_dep_classes_report).
    std::string dep_classes_report(bool all_modules = false) {
        const char* s = pb_vm_dep_classes_report(vm_, all_modules);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // Parameter names for a registered native, so scripts can call it with
    // named arguments: native_params("spawn", "kind, x, y, speed?").
    void native_params(const std::string& name, const std::string& params) {
        check(pb_vm_declare_native_params(vm_, name.c_str(), params.c_str()));
    }

    // ── Loading ──
    void load_file(const std::string& path) { check(pb_vm_load_file(vm_, path.c_str())); }
    void load_source(const std::string& source, const std::string& name = "<source>") {
        check(pb_vm_load_source(vm_, source.c_str(), name.c_str()));
    }
    bool loaded() const noexcept { return pb_vm_is_loaded(vm_); }

    // ── Bindings (script: `import io`, then binding(symbol("name"))) ──
    void set_float(const std::string& n, double v) { check(pb_vm_set_float(vm_, n.c_str(), v)); }
    void set_int(const std::string& n, int64_t v) { check(pb_vm_set_int(vm_, n.c_str(), v)); }
    void set_bool(const std::string& n, bool v) { check(pb_vm_set_bool(vm_, n.c_str(), v)); }
    void set_string(const std::string& n, const std::string& v) { check(pb_vm_set_string(vm_, n.c_str(), v.c_str())); }
    void set_vec2(const std::string& n, double x, double y) { check(pb_vm_set_vec2(vm_, n.c_str(), x, y)); }
    void set_vec3(const std::string& n, double x, double y, double z) {
        check(pb_vm_set_vec3(vm_, n.c_str(), x, y, z));
    }
    void set_floats(const std::string& n, std::span<const double> v) {
        check(pb_vm_set_floats(vm_, n.c_str(), v.data(), v.size()));
    }
    // Binds the builder's single root value.
    void set_value(const std::string& n, const BuilderRef& b) { check(pb_vm_set_value(vm_, n.c_str(), b.raw())); }
    // Build and bind in one step: vm.set_value("snap", [](BuilderRef b){ b.map(...); });
    template <class F>
        requires std::invocable<F, BuilderRef&>
    void set_value(const std::string& n, F&& fill) {
        Builder b;
        BuilderRef& r = b;
        fill(r);
        set_value(n, b);
    }
    void clear_binding(const std::string& n) { check(pb_vm_clear_binding(vm_, n.c_str())); }

    // ── petal-ui input ──
    void mouse_move(int32_t x, int32_t y) { check(pb_vm_input_mouse_move(vm_, x, y)); }
    void mouse_motion(int32_t dx, int32_t dy) { check(pb_vm_input_mouse_motion(vm_, dx, dy)); }
    void mouse_button(uint8_t button, bool down) { check(pb_vm_input_mouse_button(vm_, button, down)); }
    void scroll(double dx, double dy) { check(pb_vm_input_scroll(vm_, dx, dy)); }
    // Throws PB_ERR_INVALID_ARG for a non-canonical key name.
    void key(const std::string& name, bool down) { check(pb_vm_input_key(vm_, name.c_str(), down)); }
    void text(const std::string& utf8) { check(pb_vm_input_text(vm_, utf8.c_str())); }
    void modifiers(uint32_t bits) { check(pb_vm_input_modifiers(vm_, bits)); }
    static bool is_canonical_key(const std::string& name) { return pb_key_is_canonical(name.c_str()); }

    void begin_frame(double dt, int64_t frame, double time_seconds) {
        check(pb_vm_begin_frame(vm_, dt, frame, time_seconds));
    }
    void set_dimensions(int32_t w, int32_t h) { check(pb_vm_set_dimensions(vm_, w, h)); }
    void set_text_metrics(double advance_ratio) { check(pb_vm_set_text_metrics(vm_, advance_ratio)); }
    // advances[codepoint] = advance / font size; past the end, the set_text_metrics ratio.
    void set_text_advances(std::span<const double> advances) {
        check(pb_vm_set_text_advances(vm_, advances.data(), advances.size()));
    }
    void set_text_vertical_metrics(double baseline, double descent, double line_height, double cap_height,
                                   double x_height) {
        check(pb_vm_set_text_vertical_metrics(vm_, baseline, descent, line_height, cap_height, x_height));
    }
    void set_seed(uint64_t seed) { check(pb_vm_set_seed(vm_, seed)); }
    // Feed the events `sc` schedules for `frame`; call before begin_frame.
    // Returns how many were applied.
    size_t apply_scenario(const Scenario& sc, size_t frame) {
        size_t n = 0;
        check(pb_vm_apply_scenario(vm_, sc.raw(), frame, &n));
        return n;
    }

    // ── Running ──
    void run() { check(pb_vm_run(vm_)); }
    // Empty `state`, same program: a fresh stack without recompiling.
    void restart() { check(pb_vm_restart(vm_)); }
    Value call(const std::string& function) { return call_raw(function, nullptr); }
    Value call(const std::string& function, const BuilderRef& args) { return call_raw(function, args.raw()); }
    // Call with the arguments as JSON text: an array (by position) or an
    // object (by parameter name). The function's declared parameter types
    // settle int against float and reject an argument of the wrong kind
    // (see pb_vm_call_json).
    Value call_json(const std::string& function, const std::string& args_json = "") {
        const pb_value* out = nullptr;
        check(pb_vm_call_json(vm_, function.c_str(), args_json.c_str(), &out));
        return Value(out);
    }
    // A function's declared parameters as JSON (see pb_vm_function_json);
    // throws PB_ERR_NOT_FOUND when the last run defined no such function.
    std::string function_json(const std::string& function) {
        const char* s = pb_vm_function_json(vm_, function.c_str());
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_FOUND);
        return s;
    }
    // Direct manipulation (see pb_vm_propose_edit): the response JSON, which
    // is the report or, when the proposal failed, the error object
    // ({"error": true, ...}); it does not throw for a failed proposal.
    std::string propose_edit(const std::string& request_json) {
        const char* s = nullptr;
        pb_status st = pb_vm_propose_edit(vm_, request_json.c_str(), &s);
        if (!s) check(st);
        return s ? s : "";
    }
    // Whether the last run defined a top-level function `function`.
    bool has_function(const std::string& function) { return pb_vm_has_function(vm_, function.c_str()); }
    void clear_views() { pb_vm_clear_views(vm_); }

    // ── Tests (see "Tests" in petal_bridge.h) ──
    // The program's test blocks as JSON.
    std::string tests_json() {
        const char* s = pb_vm_tests_json(vm_);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    void test_begin(const std::string& function) { check(pb_vm_test_begin(vm_, function.c_str())); }
    // Run the test in progress; max_steps 0 = no bound.
    pb_test_step test_resume(uint64_t max_steps = 0) {
        int step = pb_vm_test_resume(vm_, max_steps);
        if (step < 0) throw Error::from_vm(vm_, PB_ERR_INVALID_ARG);
        return static_cast<pb_test_step>(step);
    }
    void test_abort(const std::string& why) { check(pb_vm_test_abort(vm_, why.c_str())); }
    // The function of the test in progress, or "" when there is none.
    std::string test_in_progress() {
        const char* s = pb_vm_test_in_progress(vm_);
        return s ? s : "";
    }
    std::string test_result_json() const {
        const char* s = pb_vm_test_result_json(vm_);
        return s ? s : "";
    }
    // Begin and resume in one call; returns the result JSON.
    std::string run_test(const std::string& function) {
        const char* s = pb_vm_run_test(vm_, function.c_str());
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // The expectations that failed outside tests since the last take.
    std::string take_expect_failures_json() {
        const char* s = pb_vm_take_expect_failures_json(vm_);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }

    // ── Output ──
    Values drain(const std::string& buffer) {
        pb_values out{nullptr, 0};
        check(pb_vm_drain(vm_, buffer.c_str(), &out));
        return Values(out);
    }
    // Segmented buffers (petal_bridge.h, "Segmented output buffers"): a
    // replayed scope is one entry naming a segment the host already has.
    void set_segmented(const std::string& buffer, bool on) {
        check(pb_vm_set_segmented(vm_, buffer.c_str(), on));
    }
    // Record templates (pb_template) on (the default) or off.
    void set_record_templates(bool on) { check(pb_vm_set_record_templates(vm_, on)); }
    pb_segments drain_segments(const std::string& buffer) {
        pb_segments out{};
        check(pb_vm_drain_segments(vm_, buffer.c_str(), &out));
        return out;
    }
    void reset_segments(const std::string& buffer) {
        check(pb_vm_reset_segments(vm_, buffer.c_str()));
    }
    std::span<const pb_draw_cmd> drain_draw() {
        const pb_draw_cmd* cmds = nullptr;
        size_t n = 0;
        check(pb_vm_drain_draw(vm_, &cmds, &n));
        return {cmds, n};
    }
    // true = grab, false = release, nullopt = no request this frame.
    std::optional<bool> take_mouse_grab() {
        int r = pb_vm_take_mouse_grab(vm_);
        if (r < 0) return std::nullopt;
        return r == 1;
    }

    // ── Hot reload ──
    std::vector<std::string> source_files() {
        const char* const* paths = nullptr;
        size_t n = 0;
        check(pb_vm_source_files(vm_, &paths, &n));
        return std::vector<std::string>(paths, paths + n);
    }
    bool sources_changed() { return pb_vm_sources_changed(vm_); }
    // The files sources_changed() reports, in source_files() order. While
    // broken (a failed load_file() or reload), sources_changed() and this also
    // cover every .ptl file under the entry file's directory, new ones included.
    std::vector<std::string> changed_sources() {
        const char* const* paths = nullptr;
        size_t n = 0;
        check(pb_vm_changed_sources(vm_, &paths, &n));
        return std::vector<std::string>(paths, paths + n);
    }
    // Throws on compile error; the old program keeps running. After a failed
    // load_file(), retries that load (fresh state).
    // Only the work the edit calls for is done: see pb_vm_reload.
    ReloadResult reload() {
        pb_reload_result r{};
        check(pb_vm_reload(vm_, &r));
        return {r.state_preserved, r.state_dropped, last_reload_kind()};
    }
    ReloadResult reload_source(const std::string& source) {
        pb_reload_result r{};
        check(pb_vm_reload_source(vm_, source.c_str(), &r));
        return {r.state_preserved, r.state_dropped, last_reload_kind()};
    }
    pb_reload_kind last_reload_kind() {
        int k = pb_vm_last_reload_kind(vm_);
        return k < 0 ? PB_RELOAD_RECOMPILED : static_cast<pb_reload_kind>(k);
    }
    // What the last reload or set_tunable did, as JSON ("" before the first).
    std::string last_reload_json() {
        const char* s = pb_vm_last_reload_json(vm_);
        return s ? s : "";
    }
    // Set one value of a top-level binding (a setting's, usually) in the
    // running program without writing the file (pb_vm_set_tunable). Returns
    // false when the value needs a reload instead (a different type or
    // shape); throws for a bad path, file or JSON.
    bool set_tunable(const std::string& path, const std::string& value_json,
                     const std::string& file = {}) {
        pb_status st = pb_vm_set_tunable(vm_, file.empty() ? nullptr : file.c_str(), path.c_str(),
                                         value_json.c_str());
        if (st == PB_ERR_NEEDS_RELOAD) return false;
        check(st);
        return true;
    }
    [[deprecated("use set_tunable")]]
    bool set_config(const std::string& path, const std::string& value_json,
                    const std::string& file = {}) {
        return set_tunable(path, value_json, file);
    }
    // The text the running program holds for a source file ("" = the entry
    // file), every set_tunable included.
    std::string source_text(const std::string& file = {}) {
        const char* s = pb_vm_source_text(vm_, file.empty() ? nullptr : file.c_str());
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_FOUND);
        return s;
    }

    // ── State / output tooling ──
    std::string state_json() {
        const char* s = pb_vm_state_json(vm_);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // The whole state as a document load_state() reads: a save point, an
    // undo step, a fork into another Vm running the same program (see
    // pb_vm_save_state for what a document carries and what it does not).
    std::string save_state() {
        const char* s = pb_vm_save_state(vm_);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // Replace the state with a saved document's; the next run() sees it.
    void load_state(const std::string& document) { check(pb_vm_load_state(vm_, document.c_str())); }
    void save_state_file(const std::string& path) { check(pb_vm_save_state_file(vm_, path.c_str())); }
    void load_state_file(const std::string& path) { check(pb_vm_load_state_file(vm_, path.c_str())); }
    // What the last save or load did, as JSON: the slots a save left out
    // ("skipped") or a load had no declaration for ("dropped").
    std::string state_report_json() const {
        const char* s = pb_vm_state_report_json(vm_);
        return s ? s : "";
    }
    // Call memoization (see pb_vm_set_memo); on by default.
    void set_memo(bool on) { check(pb_vm_set_memo(vm_, on)); }
    bool memo() const { return pb_vm_memo(vm_); }
    // The static-value cache (see pb_vm_set_static_cache); on by default.
    void set_static_cache(bool on) { check(pb_vm_set_static_cache(vm_, on)); }
    bool static_cache() const { return pb_vm_static_cache(vm_); }
    void clear_static_values() { check(pb_vm_clear_static_values(vm_)); }
    // What a reload does with static values (see pb_vm_set_static_follow,
    // pb_vm_set_static_debounce, pb_vm_flush_static_rebuilds).
    void set_static_follow(bool on) { check(pb_vm_set_static_follow(vm_, on)); }
    void set_static_debounce(double threshold_ms, double quiet_ms) {
        check(pb_vm_set_static_debounce(vm_, threshold_ms, quiet_ms));
    }
    int flush_static_rebuilds() { return pb_vm_flush_static_rebuilds(vm_); }
    // Counters, the values that could not be kept, and the warnings not yet
    // handed out (see pb_vm_static_values_json).
    std::string static_values_json() {
        const char* s = pb_vm_static_values_json(vm_);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // The findings of the loaded program's compile that did not stop it, as
    // `petal check` prints them ("" = none): above all a `const` that is not
    // constant under this VM's natives (see pb_vm_diagnostics_text). Print
    // it after a load and after a reload.
    std::string diagnostics_text(bool errors_only = true) {
        const char* s = pb_vm_diagnostics_text(vm_, errors_only);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // The same findings as JSON (see pb_vm_diagnostics_json).
    std::string diagnostics_json() {
        const char* s = pb_vm_diagnostics_json(vm_);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // What the last reload introduced, warnings included by default: print
    // it after reload() (see pb_vm_new_diagnostics_text). "" when nothing.
    std::string new_diagnostics_text(bool errors_only = false) {
        const char* s = pb_vm_new_diagnostics_text(vm_, errors_only);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // The VM profiler (see pb_vm_set_profiling / pb_vm_profile_report).
    void set_profiling(bool on) { check(pb_vm_set_profiling(vm_, on)); }
    void set_profile_slow_native_us(double us) { check(pb_vm_set_profile_slow_native_us(vm_, us)); }
    std::string profile_report(size_t top_n = 20) {
        const char* s = pb_vm_profile_report(vm_, top_n);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // What the entry script declares, as JSON (pb_vm_declarations_json): its
    // state variables, functions, classes and enums with their types and
    // `@doc` annotations.
    std::string declarations_json() {
        const char* s = pb_vm_declarations_json(vm_);
        if (!s) throw Error::from_vm(vm_, PB_ERR_NOT_LOADED);
        return s;
    }
    // A top-level state variable in the storage encoding; nullopt while it
    // has no value yet. Throws PB_ERR_NOT_FOUND for an undeclared name.
    std::optional<std::string> state_slot_json(const std::string& name) {
        const char* s = nullptr;
        check(pb_vm_state_slot_json(vm_, name.c_str(), &s));
        if (!s) return std::nullopt;
        return std::string(s);
    }
    // Sets it from that encoding.
    void set_state_slot_json(const std::string& name, const std::string& value_json) {
        check(pb_vm_set_state_slot_json(vm_, name.c_str(), value_json.c_str()));
    }
    // A top-level state variable (throws PB_ERR_NOT_FOUND if absent).
    Value state(const std::string& name) {
        const pb_value* v = nullptr;
        check(pb_vm_get_state(vm_, name.c_str(), &v));
        return Value(v);
    }
    std::vector<std::string> take_output() {
        const char* const* lines = nullptr;
        size_t n = 0;
        check(pb_vm_take_output(vm_, &lines, &n));
        return std::vector<std::string>(lines, lines + n);
    }

private:
    void check(pb_status st) const { detail::check(vm_, st); }

    Value call_raw(const std::string& function, const pb_builder* args) {
        const pb_value* out = nullptr;
        check(pb_vm_call(vm_, function.c_str(), args, &out));
        return Value(out);
    }

    static int invoke_native(pb_call* call, void* userdata) noexcept {
        try {
            Call c(call);
            (*static_cast<NativeFn*>(userdata))(c);
            return 0;
        } catch (const std::exception& e) {
            pb_call_set_error(call, e.what());
        } catch (...) {
            pb_call_set_error(call, "host native threw a non-std exception");
        }
        return 1;
    }
    static void free_native(void* userdata) noexcept { delete static_cast<NativeFn*>(userdata); }
    struct HandleFns {
        HandleValid is_valid;
        HandleDescribe describe;
    };
    static bool invoke_handle_valid(uint32_t slot, uint32_t serial, void* userdata) noexcept {
        try {
            return static_cast<HandleFns*>(userdata)->is_valid(slot, serial);
        } catch (...) {
            return false;
        }
    }
    static void invoke_handle_describe(uint32_t slot, uint32_t serial, char* out, size_t cap, void* userdata) noexcept {
        if (cap == 0) return;
        out[0] = 0;
        try {
            const std::string text = static_cast<HandleFns*>(userdata)->describe(slot, serial);
            const size_t n = text.size() < cap - 1 ? text.size() : cap - 1;
            std::memcpy(out, text.data(), n);
            out[n] = 0;
        } catch (...) {
        }
    }
    static void free_handle_fns(void* userdata) noexcept { delete static_cast<HandleFns*>(userdata); }

    pb_vm* vm_;
};

}  // namespace petal
