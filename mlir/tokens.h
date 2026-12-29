//===- tokens.h - Lexical analysis table records ----------------*- C++ -*-===//

#ifndef Z_TOKENS_H
#define Z_TOKENS_H

#include "any.h"

namespace z {

/// Dictionary matches give the address of an entry or zero (S 13.6).
/// Only an immutable dictionary header fixes the entry stride and count.
class Dictionaries {
public:
  Any matches(Sets &sets, llvm::ArrayRef<char> bytes, int begin, int end,
              int version, Any dictionary) {
    if (dictionary->few.empty())
      return sets.all;
    auto byte = [&](int at) { return uint8_t(bytes[at]); };
    auto word = [&](int at) { return (byte(at) << 8) | byte(at + 1); };
    Any result = nullptr;
    for (int number : dictionary->few) {
      int address = number ? uint16_t(number) : word(8);
      if (address < begin || address >= end)
        return sets.all;
      Any &entries = cache[address];
      if (!entries) {
        int size = address + 1 + byte(address);
        if (size + 3 > end)
          return sets.all;
        int first = size + 3, width = byte(size);
        int count = std::abs(int16_t(word(size + 1)));
        if (width < (version == 3 ? 4 : 6) || first + count * width > end)
          return sets.all;
        llvm::SmallVector<int> words{0};
        for (int i = 0; i < count; ++i)
          words.push_back(int16_t(first + i * width));
        entries = sets.listed(words);
      }
      result = sets.join(result, entries);
    }
    return result;
  }

private:
  llvm::DenseMap<int, Any> cache;
};
} // namespace z

#endif
