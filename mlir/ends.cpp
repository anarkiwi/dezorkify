//===- ends.cpp - Where the tables of a story end -------------------------===//

#include "ends.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Matchers.h"
#include "mlir/Interfaces/ControlFlowInterfaces.h"
#include "llvm/ADT/BitVector.h"
#include <set>

using namespace mlir;
using namespace z;

namespace {

/// The number of bytes that an index counts.
int widthOf(Operation *op) { return isa<Loadw, Storew>(op) ? 2 : 1; }

/// The operands of a load or a store that are the base and the index.
std::pair<Value, Value> placeOf(Operation *op) {
  unsigned first = isa<Storeb, Storew>(op);
  return {op->getOperand(first), op->getOperand(first + 1)};
}

/// A value as another one, or 0, and a constant that is added to it.
struct Sum {
  Value root;
  int by = 0;
  bool operator==(const Sum &other) const {
    return root == other.root && by == other.by;
  }
};

Sum sumOf(Value value) {
  Sum sum{value};
  for (APInt number;;) {
    Operation *op = sum.root.getDefiningOp();
    if (matchPattern(sum.root, m_ConstantInt(&number)))
      return {nullptr, sum.by + int(number.getSExtValue())};
    if (!isa_and_present<arith::AddIOp, arith::SubIOp>(op))
      return sum;
    bool less = isa<arith::SubIOp>(op);
    unsigned constant = 1;
    if (!matchPattern(op->getOperand(1), m_ConstantInt(&number))) {
      if (less || !matchPattern(op->getOperand(0), m_ConstantInt(&number)))
        return sum;
      constant = 0;
    }
    sum.by += (less ? -1 : 1) * int(number.getSExtValue());
    sum.root = op->getOperand(1 - constant);
  }
}

/// How far a value goes if the length of a table is known.
class Limit {
public:
  /// `lengths` are the values that are read from the start of the table.
  Limit(const Ends::Story &story, ArrayRef<Value> lengths, int length)
      : story(story), lengths(lengths), length(length) {}

  bool isLength(Value value) const {
    return llvm::is_contained(lengths, value);
  }

  /// The greatest number of a value in a block, if it follows from the length.
  std::optional<int> of(Value value, Block *block) {
    auto most = find(value, block);
    return most && most->second ? std::optional(most->first) : std::nullopt;
  }

private:
  /// A number, and whether it comes from the length.
  using Most = std::optional<std::pair<int, bool>>;

  /// What is left of a bound if a test holds.
  Most bound(Value value, Test test, Block *block) {
    auto compare = test.first.getDefiningOp<arith::CmpIOp>();
    if (!compare)
      return {};
    using Is = arith::CmpIPredicate;
    auto how = compare.getPredicate();
    if (!test.second)
      how = arith::invertPredicate(how);
    Value other = compare.getRhs();
    if (value != compare.getLhs()) {
      other = compare.getLhs();
      how = how == Is::sgt   ? Is::slt
            : how == Is::sge ? Is::sle
            : how == Is::eq  ? how
                             : Is::ne;
    }
    if (how != Is::slt && how != Is::sle && how != Is::eq)
      return {};
    Most most = find(other, compare->getBlock());
    if (most)
      most->first -= how == Is::slt;
    return most;
  }

  Most find(Value value, Block *block) {
    APInt number;
    if (matchPattern(value, m_ConstantInt(&number)))
      return {{number.getSExtValue(), false}};
    if (isLength(value))
      return {{length, true}};
    if (auto found = llvm::find(path, value); found != path.end()) {
      // A turn of a loop that does not add to it.
      int added = 0;
      for (auto at = found - path.begin(); at < int(path.size()); ++at)
        added += steps[at];
      return added > 0 ? Most() : Most{{INT16_MIN, false}};
    }
    if (path.size() > 32)
      return {};
    path.push_back(value);
    steps.push_back(0);
    Most most;
    for (Test test : story.tests(block, value))
      if (Most one = bound(value, test, block); one && (!most || *one < *most))
        most = one;
    if (!most) {
      if (auto argument = dyn_cast<BlockArgument>(value))
        most = join(argument);
      else if (Sum sum = sumOf(value); sum.root != value) {
        steps.back() = sum.by;
        most = find(sum.root, value.getParentBlock());
        if (most)
          most->first += sum.by;
      }
    }
    path.pop_back();
    steps.pop_back();
    return most;
  }

  /// What a block is given on all edges to it.
  Most join(BlockArgument argument) {
    Block *block = argument.getOwner();
    if (block->isEntryBlock())
      return {};
    Most most;
    for (auto edge = block->pred_begin(); edge != block->pred_end(); ++edge) {
      Operation *end = (*edge)->getTerminator();
      unsigned which = edge.getSuccessorIndex();
      Value given = cast<BranchOpInterface>(end).getSuccessorOperands(
          which)[argument.getArgNumber()];
      Most one;
      if (auto fork = dyn_cast<cf::CondBranchOp>(end);
          fork && fork.getTrueDest() != fork.getFalseDest())
        one = bound(given, {fork.getCondition(), which == 0}, *edge);
      if (!one)
        one = find(given, *edge);
      if (!one)
        return {};
      most = std::max(most, one);
    }
    return most;
  }

  const Ends::Story &story;
  ArrayRef<Value> lengths;
  int length;
  SmallVector<Value> path;
  SmallVector<int> steps;
};

/// A table and what is known of it so far.
struct Table {
  End end;
  /// Whether nothing is assumed of an access to it.
  bool open = false;

  /// Whether code reads past the end of memory, and goes on at its start.
  bool wraps() const { return end.least > 1 << 16; }
  void limit(int at, EndKind why) {
    if (!open && !wraps() && at >= end.least && at > end.start &&
        (!end.end || at < end.end))
      end.end = at, end.why = why;
  }
};

/// An operation on tables, and where these start.
struct User {
  Operation *op;
  Access access;
  /// The numbers of the base that are starts, or, for all others, the addresses
  /// that these were computed from.
  SmallVector<int, 1> own, others;
  /// All numbers of the base that are no starts.
  SmallVector<int, 1> stepped;

  Value base() const {
    return isa<Scan>(op) ? op->getOperand(1) : placeOf(op).first;
  }
  /// Its base, as a constant if only one number is left.
  Sum place() const {
    Any any = access.base;
    return any->low == any->high ? Sum{nullptr, uint16_t(any->low)}
                                 : sumOf(base());
  }
};

class Finder {
public:
  Finder(const Ends::Story &story,
         const llvm::MapVector<Operation *, Access> &accesses);

  void findStarts(SmallVectorImpl<int> &records);
  void findLengths();
  void findVectors(SmallVectorImpl<int> &records);
  void findFamilies();
  /// The tables that an operation goes to, if one can be left.
  SmallVector<End, 1> of(const User &user);

  std::vector<User> users;

private:
  Table *tableAt(int start) {
    auto after = tables.upper_bound(start);
    return starts.count(start) ? &std::prev(after)->second : nullptr;
  }
  int endBy(const User &user, Limit &limit, int start, Sum table, int width);
  void findReductions(SmallVectorImpl<int> &records);

  const Ends::Story &story;
  /// How far code certainly goes from each start.
  std::map<int, int> starts;
  /// Where the tables end that start with their length.
  std::map<int, int> lengths;
  std::map<int, Table> tables;
};

} // namespace

bool z::canBeHeader(Any base) {
  if (!base->all().empty())
    return llvm::any_of(base->all(), [](int n) { return n > 0 && n < 64; });
  // A full residue class constrains alignment alone. Use the table
  // origins for its extent, as for a completely unknown offset.
  int step = base->payload ? base->payload : base->stride;
  if ((1 << 16) % step == 0 && base->low - step < Least &&
      base->high + step > Most)
    return false;
  for (int address = 1; address < 64; ++address)
    if (base->contains(address))
      return true;
  return false;
}

Finder::Finder(const Ends::Story &story,
               const llvm::MapVector<Operation *, Access> &accesses)
    : story(story) {
  for (auto &[op, access] : accesses) {
    Any base = access.base;
    if (!base->from || base->from->few.empty())
      continue;
    User user{op, access, {}, {}, {}};
    for (int number : base->all()) {
      // The header is no table.
      if (number >= 0 && number < 64)
        continue;
      bool isStart = llvm::any_of(base->from->few, [&](int from) {
        return from == number ||
               (from >= DataOf &&
                story.objects.startingAt(from - DataOf, uint16_t(number)));
      });
      (isStart ? user.own : user.stepped).push_back(uint16_t(number));
    }
    if (base->all().empty() || !user.stepped.empty())
      for (int from : base->from->few)
        if (from < DataOf)
          user.others.push_back(uint16_t(from));
    users.push_back(std::move(user));
  }
}

/// The greatest index that a table certainly has an entry for. One that is not
/// constant has at least two numbers. If the base has several too, it is not
/// known which of them come together.
static int entryOf(const User &user) {
  Any index = user.access.index;
  int low = std::max(index->low, 0);
  // A count that is constant is the size that the code gives the table.
  if (auto scan = dyn_cast<Scan>(user.op);
      scan && matchPattern(scan.getCount(), m_Constant()) &&
      user.own.size() == 1 && user.stepped.empty() && user.others.empty())
    return std::max(index->high, 0);
  if (user.own.size() + user.stepped.size() + user.others.size() > 1)
    return index->low == index->high ? low : 0;
  if (!index->few.empty())
    return std::max(index->high, 0);
  int stride = index->stride;
  APInt by;
  if (!isa<Scan>(user.op))
    if (auto times =
            sumOf(placeOf(user.op).second).root.getDefiningOp<arith::MulIOp>())
      for (Value factor : times->getOperands())
        if (matchPattern(factor, m_ConstantInt(&by)))
          stride = std::max<int>(stride, std::abs(by.getSExtValue()));
  return low + stride;
}

/// V6 LALR reductions follow the dictionary. A vector can repeat records,
/// and the following state tables can start at odd byte addresses.
void Finder::findReductions(SmallVectorImpl<int> &records) {
  int base = story.dictionaryEnd;
  if (story.version != 6 || !base || !story.constant(base, 2))
    return;
  auto word = [&](int at) {
    auto value = story.constant(at, 2);
    return value ? int(uint16_t(*value)) : -1;
  };
  std::set<int> indexed;
  for (const User &user : users)
    if (isa<Loadw>(user.op) && !user.access.open && user.own.size() == 1 &&
        user.access.base->low == user.access.base->high &&
        user.access.index->low != user.access.index->high &&
        user.own.front() > base)
      indexed.insert(user.own.front());
  auto vector =
      llvm::find_if(indexed, [&](int at) { return word(at) == base; });
  if (vector == indexed.end())
    return;
  int start = *vector, stride = word(start + 2) - base;
  if ((stride != 10 && stride != 12) || (start - base) % stride)
    return;
  for (int at = base; at < start; at += stride) {
    auto routine = story.constant(at + 2, 2);
    if (!routine || !story.routine(*routine))
      return;
  }
  llvm::BitVector seen((start - base) / stride);
  int end = start;
  for (int at = word(end); at >= base && at < start; at = word(end)) {
    if ((at - base) % stride)
      return;
    seen.set((at - base) / stride);
    end += 2;
  }
  if (!seen.all() || starts.at(start) > end)
    return;
  auto states = std::next(vector);
  if (states == indexed.end())
    return;
  int count = word(*states);
  if (count <= 0 || word(*states + 2 * count) != *states - 4)
    return;
  for (int i = 1; i <= count; ++i) {
    int state = word(*states + 2 * i);
    if (state < end || state >= *states)
      return;
  }
  for (const User &user : users)
    if (user.access.open)
      for (ArrayRef<int> all : {user.own, user.others})
        for (int at : all)
          if (base <= at && at < *states + 2 * (count + 1))
            return;
  starts[end];
  for (int at = base; at < start; at += stride)
    records.push_back(at);
}

void Finder::findStarts(SmallVectorImpl<int> &records) {
  auto reach = [&](int start, int from, const User &user) {
    int &cover = starts[start];
    cover = std::max(cover, from + widthOf(user.op) * (entryOf(user) + 1));
  };
  for (const User &user : users) {
    for (int start : user.own)
      reach(start, start, user);
    // A pointer that goes through a table is no start, but where it comes from.
    for (int from : user.others)
      if (user.stepped.empty() && user.access.base->contains(int16_t(from)))
        starts[from];
    if (user.others.size() == 1)
      for (int number : user.stepped)
        if (number > user.others[0])
          reach(user.others[0], number, user);
  }
  for (auto [start, end] : lengths)
    starts[start] = std::max(starts[start], end);
  findReductions(records);
  for (int start : records)
    starts[start];
  // What starts in what is read through another start is a view of its table.
  Table *last = nullptr;
  for (auto [start, cover] : starts) {
    if (!last || start >= last->end.least)
      last = &tables[start], last->end.start = last->end.least = start;
    last->end.least = std::max(last->end.least, cover);
  }
  for (auto &[start, table] : tables) {
    // Code that goes past a bound takes what is there as no other area.
    End &end = table.end;
    auto bound =
        llvm::lower_bound(story.bounds, std::max(start + 1, end.least));
    end.most = bound == story.bounds.end() || table.wraps() ? 0 : *bound;
    end.end = end.most;
    end.why = EndKind::Format;
  }
  for (const User &user : users)
    if (user.access.open)
      for (ArrayRef<int> all : {user.own, user.others})
        for (int start : all)
          if (Table *table = tableAt(start))
            table->open = true;
  for (auto table = tables.begin(); table != tables.end(); ++table)
    if (auto next = std::next(table); next != tables.end())
      table->second.limit(next->first, EndKind::Next);
  for (auto [start, end] : lengths)
    if (tables.count(start))
      tables[start].limit(end, EndKind::Length);
}

/// Where a table ends if an operation goes through it as far as its length
/// says, or 0.
int Finder::endBy(const User &user, Limit &limit, int start, Sum table,
                  int width) {
  auto scan = dyn_cast<Scan>(user.op);
  Value index = scan ? scan.getCount() : placeOf(user.op).second;
  Sum from = user.place();
  int by = from.by - table.by;
  if (from.root != table.root || by < 0)
    return 0;
  // Of the constants only the table itself and what comes after its length are
  // known to be in it.
  if (!from.root && by > width)
    return 0;
  APInt form;
  if (scan && !(limit.isLength(index) &&
                matchPattern(scan.getForm(), m_ConstantInt(&form))))
    return 0;
  auto most = limit.of(index, user.op->getBlock());
  if (!most)
    return 0;
  return start + by +
         (scan ? *most * int(form.getZExtValue() & 127)
               : widthOf(user.op) * (*most + 1));
}

/// A counted vector of pointers to contiguous, counted word arrays.
/// Both the vector count and the individual lengths must fit in fixed memory.
void Finder::findVectors(SmallVectorImpl<int> &records) {
  for (const User &user : users) {
    if (!isa<Loadw>(user.op) || user.access.open || user.own.size() != 1 ||
        user.access.index->low != user.access.index->high ||
        user.access.index->low)
      continue;
    int start = user.own.front();
    auto count = story.constant(start, 2);
    if (!count || *count < 2 || !story.constant(start + 2 * *count, 2))
      continue;
    SmallVector<int> roots;
    int next = 0;
    for (int i = 1; i <= *count; ++i) {
      auto slot = story.constant(start + 2 * i, 2);
      if (!slot)
        break;
      int at = uint16_t(*slot);
      if (i > 1 && at != next)
        break;
      auto size = story.constant(at, 2);
      if (!size || *size <= 0)
        break;
      next = at + 2 * (*size + 1);
      if (next > start || !story.constant(next - 2, 2))
        break;
      roots.push_back(at);
    }
    if (int(roots.size()) != *count)
      continue;
    lengths[start] = std::max(lengths[start], start + 2 * (*count + 1));
    records.append(roots);
  }
}

/// Tables that start with their own length, if code uses it as one.
void Finder::findLengths() {
  auto isLength = [](const User &user) {
    return isa<Loadb, Loadw>(user.op) && sumOf(user.op->getOperand(1)) == Sum{};
  };
  for (const User &load : users) {
    if (!isLength(load))
      continue;
    SmallVector<Value> values;
    for (const User &user : users)
      if (isLength(user) && user.place() == load.place() &&
          widthOf(user.op) == widthOf(load.op))
        values.push_back(user.op->getResult(0));
    for (int start : load.own) {
      auto length = story.constant(start, widthOf(load.op));
      if (!length)
        continue;
      Limit limit(story, values, *length);
      for (const User &user : users)
        if (user.op != load.op)
          lengths[start] =
              std::max(lengths[start], endBy(user, limit, start, load.place(),
                                             widthOf(load.op)));
    }
  }
}

/// Tables that one value is an index of have the same number of entries, so the
/// shortest limits the others.
void Finder::findFamilies() {
  struct Member {
    Table *table;
    int from, width;
  };
  llvm::MapVector<Value, SmallVector<Member>> families;
  for (const User &user : users) {
    if (isa<Scan>(user.op) || user.own.size() != 1 || !user.others.empty())
      continue;
    // An index that is multiplied goes to records, whose sizes can differ.
    Sum index = sumOf(placeOf(user.op).second);
    int width = widthOf(user.op);
    if (index.root && !index.root.getDefiningOp<arith::MulIOp>())
      families[index.root].push_back(
          {tableAt(user.own[0]), user.own[0] + width * index.by, width});
  }
  std::vector<std::pair<Table *, int>> found;
  for (auto &[index, members] : families) {
    int count = INT_MAX;
    std::map<Table *, int64_t> ends;
    for (const Member &one : members)
      if (int end = one.table->end.end)
        count = std::min(count, (end - one.from) / one.width);
    for (const Member &one : members)
      ends[one.table] =
          std::max(ends[one.table], one.from + int64_t(count) * one.width);
    // If code goes past that in one of them, they share nothing.
    if (ends.size() > 1 && llvm::all_of(ends, [](auto &one) {
          return one.second >= one.first->end.least;
        }))
      found.insert(found.end(), ends.begin(), ends.end());
  }
  for (auto [table, end] : found)
    table->limit(end, EndKind::Family);
}

SmallVector<End, 1> Finder::of(const User &user) {
  const Access &access = user.access;
  // Whether all that it goes to is in the table of its base. The header has
  // none that could end.
  auto stays = [&](int number) {
    if (number >= 0 && number < 64)
      return true;
    int at = uint16_t(number);
    auto after = tables.upper_bound(at);
    return after != tables.begin() && access.index->low >= 0 &&
           at + widthOf(user.op) * (access.index->high + 1) <=
               std::prev(after)->second.end.end;
  };
  ArrayRef<int> numbers = access.base->all();
  // Of data of properties whose address is not known there can be much.
  if (access.open || (!numbers.empty() && llvm::all_of(numbers, stays)) ||
      ((user.own.empty() || !user.others.empty()) &&
       access.base->from->high >= DataOf))
    return {};
  SmallVector<End, 1> all;
  for (ArrayRef<int> some : {user.own, user.others})
    for (int start : some) {
      Table *table = tableAt(start);
      if (!table || !table->end.end)
        return {};
      if (llvm::none_of(all, [&](const End &end) {
            return end.start == table->end.start;
          }))
        all.push_back(table->end);
    }
  llvm::sort(all, [](const End &a, const End &b) { return a.start < b.start; });
  return all;
}

Ends::Ends(const Story &story,
           const llvm::MapVector<Operation *, Access> &accesses,
           ArrayRef<int> roots)
    : records(roots) {
  Finder finder(story, accesses);
  finder.findLengths();
  finder.findVectors(records);
  finder.findStarts(records);
  finder.findFamilies();
  for (const User &user : finder.users)
    if (auto all = finder.of(user); !all.empty())
      ends[user.op] = std::move(all);
}

bool Ends::refine(const Ends &previous) {
  bool improved = false;
  for (const auto &[op, old] : previous.ends) {
    auto next = of(op);
    if (next.size() != old.size() ||
        !std::equal(old.begin(), old.end(), next.begin(),
                    [](const End &before, const End &after) {
                      return before.start == after.start &&
                             after.end <= before.end;
                    })) {
      ends[op] = old;
      continue;
    }
    for (auto [before, after] : llvm::zip(old, next))
      improved |= after.end < before.end;
  }
  return improved || ends.size() > previous.ends.size();
}
