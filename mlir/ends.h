//===- ends.h - Where the tables of a story end -----------------*- C++ -*-===//
//
// The tables of docs/pcode.md, found from what all accesses of a completed run
// of the analysis can be. A table starts at an address that a base is, and not
// at one that a base was computed to from another or that lies in what is read
// through another. It ends where its own length says, where a structure of the
// Standard starts or ends, where the next table starts, or where a table ends
// that the same index is used on.
//
//===----------------------------------------------------------------------===//

#ifndef Z_ENDS_H
#define Z_ENDS_H

#include "any.h"
#include "objects.h"
#include "z.h"
#include "llvm/ADT/MapVector.h"
#include <map>

namespace z {

/// A test that is behind a block, and whether it holds.
using Test = std::pair<mlir::Value, bool>;

/// What the operands of an operation on a table can be.
struct Access {
  Any base, index;
  /// Whether nothing may be assumed of it.
  bool open;
};

/// Whether a base is known to be able to be in the header, which is no table.
/// 0 is no address, and of a base that can be any number this says nothing.
bool canBeHeader(Any base);

/// Where a table is. Its end is at least where the accesses go whose index has
/// a bound, and at most where the next area of the Standard starts.
struct End {
  EndKind why;
  int start, end, least, most;
};

class Ends {
public:
  /// What a completed run knows of the story.
  struct Story {
    const Objects &objects;
    /// Where areas that the Standard gives a meaning start and end, in order.
    std::vector<int> bounds;
    /// What a byte or a word is if it is in memory that cannot change.
    llvm::function_ref<std::optional<int>(int address, int width)> constant;
    /// The tests of a value that all paths to a block take.
    llvm::function_ref<llvm::ArrayRef<Test>(mlir::Block *, mlir::Value)> tests;
    int version, dictionaryEnd;
    /// Whether a packed word identifies a lifted routine.
    llvm::function_ref<bool(int)> routine;
  };

  /// Fixed record blocks targeted by a contiguous vector of word pointers.
  llvm::SmallVector<int> records;

  Ends() = default;
  Ends(const Story &story,
       const llvm::MapVector<mlir::Operation *, Access> &accesses,
       llvm::ArrayRef<int> starts);

  /// The ends of the tables that an operation goes to, in order. Tables without
  /// one are not there.
  llvm::ArrayRef<End> of(mlir::Operation *op) const {
    auto found = ends.find(op);
    return found == ends.end() ? llvm::ArrayRef<End>() : found->second;
  }

  /// Keep prior intervals when rediscovery changes their table partition.
  bool refine(const Ends &previous);

private:
  llvm::DenseMap<mlir::Operation *, llvm::SmallVector<End, 1>> ends;
};

} // namespace z

#endif
