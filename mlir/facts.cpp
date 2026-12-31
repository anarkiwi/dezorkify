//===- facts.cpp - The file of facts --------------------------------------===//

#include "facts.h"
#include "basis.h"
#include "emission.h"
#include "idioms.h"
#include "roles.h"
#include "solution.h"
#include "z.h"
#include "llvm/ADT/StringMap.h"
#include "llvm/Support/JSON.h"
#include "llvm/Support/raw_ostream.h"

using namespace mlir;
namespace json = llvm::json;

namespace {

constexpr int Major = 1, Minor = 2;

/// Texts of JSON without equal ones, which have numbers in order.
class Shared {
public:
  unsigned add(function_ref<void(json::OStream &)> write) {
    std::string text;
    llvm::raw_string_ostream out(text);
    json::OStream to(out);
    write(to);
    auto [found, isNew] = numbers.try_emplace(text, all.size());
    if (isNew)
      all.push_back(found->getKey());
    return found->second;
  }

  void write(json::OStream &to) const {
    to.array([&] {
      for (StringRef text : all)
        to.rawValue(text);
    });
  }

private:
  llvm::StringMap<unsigned> numbers;
  std::vector<StringRef> all;
};

/// An operation that is no constant, with what holds before its block if it is
/// the first there.
struct Place {
  unsigned pc, fact;
  Operation *op;
  ArrayAttr globals;
  DenseI8ArrayAttr needs;
};

/// Project the promoted CFG onto instruction entries. Stack shuffles and
/// branches inside an opcode can introduce several blocks at the same PC.
using Flow = std::vector<SmallVector<unsigned, 4>>;
static LogicalResult project(func::FuncOp fn, DominanceInfo &dom, Flow &flow,
                             bool &irreducible) {
  auto next = fn->getAttrOfType<DenseI32ArrayAttr>("z.source");
  if (!next)
    return success();
  auto &prologue = fn.front();
  if (prologue.getNumSuccessors() != 1)
    return fn.emitError("missing entry branch");
  llvm::MapVector<unsigned, Block *> starts;
  llvm::DenseMap<Block *, unsigned> pc;
  for (Block &block : llvm::drop_begin(fn.getBody())) {
    auto loc = dyn_cast<FileLineColLoc>(block.getTerminator()->getLoc());
    if (!loc || loc.getFilename() != "story")
      return fn.emitError("missing source location");
    if (starts.insert({loc.getLine(), &block}).second)
      pc[&block] = loc.getLine();
  }
  if (starts.size() != size_t(next.size()))
    return fn.emitError("incomplete instruction map");
  Block *entry = prologue.getSuccessor(0);
  llvm::DenseMap<Block *, SmallVector<Block *, 2>> edges;
  for (auto [index, item] : llvm::enumerate(starts)) {
    Block *start = item.second;
    auto &out = edges[start];
    SmallVector<Block *> work{start};
    llvm::SmallPtrSet<Block *, 4> seen;
    while (!work.empty()) {
      for (auto *to : work.pop_back_val()->getSuccessors()) {
        if (!seen.insert(to).second)
          continue;
        if (pc.contains(to))
          out.push_back(to);
        else
          work.push_back(to);
      }
    }
    if (out.size() > 2)
      return fn.emitError("too many instruction successors");
    if (out.size() == 2 && pc.lookup(out.back()) == unsigned(next[index]))
      std::swap(out.front(), out.back());
  }
  // Visit the taken edge first so fallthrough stays adjacent in reverse
  // postorder.
  SmallVector<std::pair<Block *, bool>> stack{{entry, false}};
  llvm::DenseSet<Block *> visited;
  while (!stack.empty()) {
    auto [block, done] = stack.pop_back_val();
    if (!done) {
      if (visited.insert(block).second) {
        stack.emplace_back(block, true);
        for (Block *to : edges[block])
          stack.emplace_back(to, false);
      }
      continue;
    }
    auto *parent = dom.getNode(block);
    if (block != entry) {
      do {
        parent = parent->getIDom();
      } while (parent && !pc.contains(parent->getBlock()));
    }
    if (!parent || !pc.contains(block))
      return fn.emitError("invalid instruction dominance");
    auto &row = flow.emplace_back();
    row.push_back(pc.lookup(block));
    row.push_back(pc.lookup(parent->getBlock()));
    for (Block *to : edges[block])
      row.push_back(pc.lookup(to));
  }
  if (flow.size() != starts.size())
    return fn.emitError("unreachable source instruction");
  std::reverse(flow.begin(), flow.end());
  llvm::DenseSet<unsigned> earlier;
  for (auto &row : flow) {
    earlier.insert(row.front());
    for (auto target : ArrayRef<unsigned>(row).drop_front(2))
      if (earlier.contains(target) &&
          !dom.dominates(starts.lookup(target), starts.lookup(row.front())))
        irreducible = true;
  }
  return success();
}

class Writer {
public:
  Writer(ModuleOp module, const z::Told &told, const z::Solution &solution)
      : module(module), told(told), solution(solution), symbols(module) {}

  LogicalResult collect();
  void write(json::OStream &to);

private:
  LogicalResult collect(Block &block, std::vector<Place> &places);
  FailureOr<unsigned> fact(Operation &op, bool never, std::optional<int> why);
  unsigned need(int bits);
  unsigned value(Attribute known, std::optional<int> bits);
  void names(json::OStream &to, StringRef key, Attribute all);
  void addGlobals(const Place &place);
  void writeStory(json::OStream &to);

  bool startup = false;
  ModuleOp module;
  const z::Told &told;
  const z::Solution &solution;
  SymbolTable symbols;
  Shared needs, values, facts;
  /// The number of each value by its attribute and what it needs, or -1.
  llvm::DenseMap<std::pair<Attribute, int>, unsigned> known;
  struct Code {
    std::optional<int> address;
    std::vector<Place> places;
    Flow flow;
    bool irreducible = false;
    z::SourceFrame frame;
    SmallVector<std::array<unsigned, 3>> bounds, loads;
    std::optional<unsigned> arity;
  };
  std::vector<Code> routines;
  /// The operations that have globals, and where each global changes.
  std::vector<unsigned> blocks;
  std::vector<std::vector<std::pair<unsigned, unsigned>>> columns;
  unsigned count = 0;
  struct Source {
    std::optional<int> routine;
    unsigned pc, ordinal;
  };
  DenseMap<Operation *, Source> sources;
  unsigned roleNeeds = 0;
};

} // namespace

/// The byte of a fact, if there is one.
static std::optional<int> bitsAt(DenseI8ArrayAttr needs, size_t n) {
  if (!needs || needs.empty())
    return std::nullopt;
  return uint8_t(needs[n]);
}

unsigned Writer::need(int bits) {
  return needs.add([&](json::OStream &to) {
    to.object([&] {
      to.attributeArray("assumptions", [&] {
        for (auto [place, name] : llvm::enumerate(z::Assumptions))
          if (bits >> place & 1)
            to.value(name);
      });
      to.attribute("proven", (bits & uint8_t(z::Proven)) != 0);
    });
  });
}

unsigned Writer::value(Attribute any, std::optional<int> bits) {
  // What can be anything needs nothing.
  if (isa<UnitAttr>(any))
    bits.reset();
  auto [found, isNew] = known.try_emplace({any, bits.value_or(-1)}, 0);
  if (!isNew)
    return found->second;
  std::optional<unsigned> why;
  if (bits)
    why = need(*bits);
  return found->second = values.add([&](json::OStream &to) {
    to.object([&] {
      if (auto numbers = dyn_cast<z::NumbersAttr>(any))
        to.attributeArray("numbers", [&] {
          for (int number : numbers.getNumbers())
            to.value(number);
        });
      if (auto range = dyn_cast<z::RangeAttr>(any))
        to.attributeArray("range", [&] {
          for (int n : {range.getLow(), range.getHigh(), range.getStride()})
            to.value(n);
        });
      if (why)
        to.attribute("needs", *why);
    });
  });
}

/// A list of names, unless there is none.
void Writer::names(json::OStream &to, StringRef key, Attribute all) {
  if (auto list = dyn_cast_if_present<ArrayAttr>(all))
    to.attributeArray(key, [&] {
      for (StringAttr name : list.getAsRange<StringAttr>())
        to.value(name.getValue());
    });
}

/// `never` and `why` are of the block up to here.
FailureOr<unsigned> Writer::fact(Operation &op, bool never,
                                 std::optional<int> why) {
  auto results = solution.lookup(&op);
  startup |= results.contains("z.start_address");
  for (NamedAttribute attribute : op.getAttrs())
    if (attribute.getName().strref().starts_with("z.") &&
        attribute.getName() != "z.given" &&
        !z::Solution::owns(attribute.getName()))
      return op.emitError("the file of facts has no place for ")
             << attribute.getName();
  auto bits = results.getAs<DenseI8ArrayAttr>("z.needs");
  auto list = [&](StringRef name, std::optional<size_t> first) {
    SmallVector<unsigned> all;
    if (auto facts = results.getAs<ArrayAttr>(name))
      for (auto [n, any] : llvm::enumerate(facts))
        all.push_back(
            value(any, first ? bitsAt(bits, *first + n) : std::nullopt));
    return all;
  };
  std::pair<StringRef, SmallVector<unsigned>> lists[] = {
      {"in", list("z.in", 0)},
      {"out", list("z.out", op.getNumOperands())},
      {"from", list("z.from", std::nullopt)},
      {"apart", list("z.apart", std::nullopt)},
  };
  std::optional<SmallVector<int>> targets;
  if (auto names = results.getAs<ArrayAttr>("targets")) {
    targets.emplace();
    for (auto name : names.getAsRange<FlatSymbolRefAttr>()) {
      Operation *target = symbols.lookup(name.getValue());
      auto address = target->getAttrOfType<IntegerAttr>("z.address");
      if (!address)
        return op.emitError("the target ") << name << " has no address";
      targets->push_back(address.getInt());
    }
    llvm::sort(*targets);
    if (!never)
      why = bitsAt(bits, op.getNumOperands() + op.getNumResults());
  }
  std::optional<unsigned> needed;
  if (why)
    needed = need(*why);
  return facts.add([&](json::OStream &to) {
    to.object([&] {
      to.attribute("name", op.getName().getStringRef());
      if (auto at = results.getAs<IntegerAttr>("z.start_address"))
        to.attribute("start_address", at.getInt());
      if (never)
        to.attribute("never", true);
      for (auto &[key, all] : lists)
        if (!all.empty())
          to.attributeArray(key, [&, &all = all] {
            for (unsigned number : all)
              to.value(number);
          });
      if (auto ends = results.getAs<ArrayAttr>("z.ends"))
        to.attributeArray("ends", [&] {
          for (auto end : ends.getAsRange<z::EndAttr>())
            to.object([&] {
              to.attribute("why", z::stringifyEndKind(end.getWhy()));
              to.attribute("start", end.getStart());
              to.attribute("end", end.getEnd());
              to.attribute("least", end.getLeast());
              to.attribute("most", end.getMost());
            });
        });
      if (targets)
        to.attributeArray("targets", [&] {
          for (int address : *targets)
            to.value(address);
        });
      if (needed)
        to.attribute("needs", *needed);
      names(to, "assumes", results.get("z.assumes"));
    });
  });
}

LogicalResult Writer::collect(Block &block, std::vector<Place> &places) {
  ArrayAttr globals;
  DenseI8ArrayAttr needs;
  bool never = false;
  std::optional<int> why;
  for (Operation &op : block) {
    auto results = solution.lookup(&op);
    if (auto all = results.getAs<ArrayAttr>("z.globals")) {
      globals = all;
      needs = results.getAs<DenseI8ArrayAttr>("z.needs_globals");
    }
    if (results.contains("z.never")) {
      never = true;
      why = bitsAt(results.getAs<DenseI8ArrayAttr>("z.needs"), 0);
    }
    // The passes before the analysis add constants and merge them.
    if (op.hasTrait<OpTrait::ConstantLike>())
      continue;
    if (op.getName().getDialectNamespace() == "memref")
      return op.emitError("the file of facts needs p-code without slots");
    auto location = dyn_cast<FileLineColLoc>(op.getLoc());
    // The parser gives its own location to an operation without one.
    if (!location || location.getFilename() != "story")
      return op.emitError("the file of facts needs the address of each "
                          "instruction");
    FailureOr<unsigned> found = fact(op, never, why);
    if (failed(found))
      return failure();
    places.push_back({location.getLine(), *found, &op, globals, needs});
    globals = {};
  }
  return success();
}

void Writer::addGlobals(const Place &place) {
  unsigned block = blocks.size();
  blocks.push_back(count);
  columns.resize(place.globals.size());
  for (auto [n, any] : llvm::enumerate(place.globals)) {
    unsigned number = value(any, bitsAt(place.needs, n));
    if (columns[n].empty() || columns[n].back().second != number)
      columns[n].push_back({block, number});
  }
}

LogicalResult Writer::collect() {
  if (!module->getAttrOfType<StringAttr>("z.sha256") ||
      !module->getAttrOfType<DenseIntElementsAttr>("z.bytes"))
    return module.emitError("the file of facts needs the story of the module");
  llvm::DenseMap<Operation *, unsigned> arities;
  if (told.dominance)
    module.walk([&](func::CallOp call) {
      if (auto *target = symbols.lookup(call.getCallee())) {
        auto given = call->getAttrOfType<IntegerAttr>("z.given");
        auto &count = arities[target];
        count = std::max(count, given ? unsigned(given.getInt())
                                      : call.getNumOperands());
      }
    });
  for (auto function : module.getOps<func::FuncOp>()) {
    Code code;
    if (told.dominance &&
        failed(project(function, *told.dominance, code.flow, code.irreducible)))
      return failure();
    if (!code.flow.empty()) {
      if (failed(code.frame.analyze(function, *told.equals, code.flow)))
        return failure();
      code.bounds = z::stringBounds(function, code.loads);
    }
    if (!code.flow.empty() && arities.contains(function))
      code.arity = arities.lookup(function);
    if (auto address = function->getAttrOfType<IntegerAttr>("z.address"))
      code.address = address.getInt();
    for (Block &block : function.getBody())
      if (failed(collect(block, code.places)))
        return failure();
    // Operations of one instruction keep their order.
    llvm::stable_sort(code.places, [](const Place &a, const Place &b) {
      return a.pc < b.pc;
    });
    unsigned pc = 0, ordinal = 0;
    for (const Place &place : code.places) {
      if (told.roles) {
        if (pc != place.pc) {
          pc = place.pc;
          ordinal = 0;
        }
        if (isa<z::Loadw, z::Prop, z::Get>(place.op))
          sources[place.op] = {code.address, pc, ordinal};
        ++ordinal;
      }
      if (place.globals)
        addGlobals(place);
      ++count;
    }
    routines.push_back(std::move(code));
  }
  if (told.roles && !told.roles->words.empty())
    roleNeeds = need(told.roles->needs);
  return success();
}

void Writer::writeStory(json::OStream &to) {
  auto bytes = module->getAttrOfType<DenseIntElementsAttr>("z.bytes");
  SmallVector<uint8_t> head;
  for (APInt byte : llvm::make_range(bytes.value_begin<APInt>(),
                                     bytes.value_begin<APInt>() +
                                         std::min<int64_t>(64, bytes.size())))
    head.push_back(byte.getZExtValue());
  head.resize(64);
  std::string serial;
  for (uint8_t byte : ArrayRef(head).slice(0x12, 6)) {
    if (byte >= 0x80)
      serial += char(0xc0 | byte >> 6);
    serial += byte < 0x80 ? char(byte) : char(0x80 | (byte & 0x3f));
  }
  to.attributeObject("story", [&] {
    to.attribute("sha256",
                 module->getAttrOfType<StringAttr>("z.sha256").getValue());
    to.attribute("release", head[2] << 8 | head[3]);
    to.attribute("serial", serial);
    to.attribute("checksum", head[0x1c] << 8 | head[0x1d]);
  });
}

void Writer::write(json::OStream &to) {
  to.object([&] {
    to.attributeArray("version", [&] {
      to.value(Major);
      to.value(startup ? 5
               : llvm::any_of(routines,
                              [](const Code &c) { return !c.flow.empty(); })
                   ? 4
               : told.roles ? Minor
                            : 1);
    });
    if (auto version = module->getAttrOfType<StringAttr>("z.dezorkify"))
      to.attribute("dezorkify", version.getValue());
    writeStory(to);
    to.attributeObject("options", [&] {
      to.attributeArray("assume", [&] {
        for (StringRef name : told.assumed)
          to.value(name);
      });
      to.attributeArray("open", [&] {
        for (unsigned pc : told.open)
          to.value(pc);
      });
      to.attribute("globals", told.globals);
      to.attribute("basis", told.basis);
    });
    names(to, "assumes", solution.get(module, "z.assumes"));
    if (auto runs = solution.get<DictionaryAttr>(module, "z.without"))
      to.attributeObject("without", [&] {
        for (NamedAttribute run : runs)
          names(to, run.getName(), run.getValue());
      });
    std::pair<StringRef, const Shared &> tables[] = {
        {"needs", needs}, {"values", values}, {"facts", facts}};
    for (auto &[key, table] : tables) {
      to.attributeBegin(key);
      table.write(to);
      to.attributeEnd();
    }
    to.attributeArray("routines", [&] {
      for (const Code &code : routines)
        to.object([&] {
          if (code.address)
            to.attribute("address", *code.address);
          if (code.arity)
            to.attribute("arity", *code.arity);
          if (!code.flow.empty())
            to.attributeArray("flow", [&] {
              for (const auto &row : code.flow)
                to.array([&] {
                  for (unsigned word : row)
                    to.value(word);
                });
            });
          if (!code.flow.empty()) {
            to.attribute("checked", code.frame.checked);
            to.attribute("irreducible", code.irreducible);
            to.attributeArray("frame", [&] {
              for (auto &[pc, site] : code.frame.sites)
                to.array([&] {
                  to.value(pc);
                  to.value(site.live);
                  to.value(site.ordered);
                  to.value(site.unusedResult);
                  to.value(site.pops);
                  to.value(site.alternatives);
                  to.array([&] {
                    for (auto input : site.inputs)
                      to.value(input);
                  });
                  to.value(site.required);
                  to.value(site.explicitStack);
                  to.array([&] {
                    for (auto user : site.users)
                      to.value(user);
                  });
                });
            });
            to.attributeArray("load_bases", [&] {
              for (auto base : code.frame.bases)
                to.value(base);
            });
            auto records = [&](StringRef name, const auto &rows) {
              if (!rows.empty())
                to.attributeArray(name, [&] {
                  for (auto &row : rows)
                    to.array([&] {
                      for (auto n : row)
                        to.value(n);
                    });
                });
            };
            records("selects", code.frame.selects);
            records("string_bounds", code.bounds);
            records("checked_loads", code.loads);
          }
          to.attributeArray("code", [&] {
            ArrayRef<Place> rest = code.places;
            while (!rest.empty()) {
              unsigned pc = rest.front().pc;
              to.array([&] {
                to.value(pc);
                for (; !rest.empty() && rest.front().pc == pc;
                     rest = rest.drop_front())
                  to.value(rest.front().fact);
              });
            }
          });
        });
    });
    if (told.roles && !told.roles->callbacks.empty())
      to.attributeArray("callbacks", [&] {
        for (auto &group : told.roles->callbacks)
          to.object([&] {
            to.attributeArray("sites", [&] {
              for (auto [pc, index, word] : group.sites)
                to.array([&] {
                  to.value(pc);
                  to.value(index);
                  to.value(word);
                });
            });
            to.attributeArray("witnesses", [&] {
              for (auto word : group.witnesses)
                to.value(word);
            });
          });
      });
    if (told.roles && !told.roles->types.empty())
      to.attributeArray("types", [&] {
        for (auto &[key, mask] : told.roles->types) {
          auto [kind, id, field] = key;
          to.array([&] {
            to.value(kind);
            to.value(id);
            to.value(field);
            to.value(mask);
          });
        }
      });
    if (told.roles)
      to.attributeArray("roles", [&] {
        for (auto &entry : told.roles->words)
          to.object([&] {
            to.attribute("address", entry.first);
            to.attribute("word", entry.second.value);
            to.attribute("role", entry.second.role);
            to.attribute("needs", roleNeeds);
            to.attributeArray("reasons", [&] {
              for (StringRef reason : entry.second.reasons)
                to.value(reason);
            });
            to.attributeArray("sources", [&] {
              for (const auto &[op, span, demand] : entry.second.sources)
                to.object([&] {
                  to.attribute("demand", demand);
                  to.attributeObject("span", [&] {
                    to.attribute("low", span.low);
                    to.attribute("high", span.high);
                    to.attribute("step", span.step);
                    to.attribute("width", span.width);
                  });
                  const Source &source = sources.at(op);
                  if (source.routine)
                    to.attribute("routine", *source.routine);
                  to.attribute("pc", source.pc);
                  to.attribute("ordinal", source.ordinal);
                  to.attribute("name", op->getName().getStringRef());
                });
            });
          });
      });
    if (told.globals)
      to.attributeObject("globals", [&] {
        to.attributeArray("blocks", [&] {
          for (unsigned block : blocks)
            to.value(block);
        });
        to.attributeArray("columns", [&] {
          for (auto &column : columns)
            to.array([&] {
              for (auto [block, number] : column) {
                to.value(block);
                to.value(number);
              }
            });
        });
      });
  });
}

LogicalResult z::writeFacts(ModuleOp module, StringRef path, const Told &told,
                            const Solution &solution) {
  Writer writer(module, told, solution);
  if (failed(writer.collect()))
    return failure();
  llvm::Error error =
      llvm::writeToOutput(path, [&](raw_ostream &out) -> llvm::Error {
        json::OStream to(out);
        writer.write(to);
        out << '\n';
        return llvm::Error::success();
      });
  if (error)
    return module.emitError("cannot write the facts: ")
           << llvm::toString(std::move(error));
  return success();
}

unsigned z::Solution::annotate(ModuleOp module) const {
  unsigned changed = 0;
  auto none = ArrayAttr::get(module.getContext(), {});
  module.walk([&](Operation *op) {
    auto old = op->getRawDictionaryAttrs();
    auto facts = lookup(op);
    auto semantic = inputs(old);
    auto next = facts;
    if (!semantic.empty() || isa<Dispatch>(op)) {
      NamedAttrList attrs(semantic);
      for (NamedAttribute attr : facts)
        if (attr.getName() != "targets")
          attrs.append(attr);
      next = attrs.getDictionary(module.getContext());
    }
    bool different = old != next;
    if (different)
      op->setDiscardableAttrs(next);
    if (auto dispatch = dyn_cast<Dispatch>(op)) {
      auto targets = facts.getAs<ArrayAttr>("targets");
      auto list = targets ? targets : none;
      if (dispatch.getTargets() != list ||
          dispatch.getComplete() != bool(targets)) {
        dispatch.setTargetsAttr(list);
        dispatch.setComplete(bool(targets));
        different = true;
      }
    }
    changed += different;
  });
  return changed;
}
