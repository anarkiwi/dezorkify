//===- callbacks.h - Packed callback arguments -----------------*- C++ -*-===//

#ifndef Z_CALLBACKS_H
#define Z_CALLBACKS_H

#include "roles.h"
#include "solution.h"
#include "z.h"
#include <set>

namespace z {

enum class CallbackUse { Compatible, Numeric, Other };

/// A packed argument can also be a byte address. Collect other routine
/// constants reaching the same parameter, leaving address collisions to
/// the layout of the story's recovered data.
inline void callbackArguments(
    mlir::ModuleOp module, mlir::SymbolTable &symbols, const Solution &solution,
    llvm::function_ref<mlir::BlockArgument(mlir::Value)> formal,
    llvm::function_ref<CallbackUse(mlir::Value)> role, Roles &out) {
  using namespace mlir;
  struct Parameter {
    SmallVector<Value, 1> wrappers;
    SmallVector<std::tuple<unsigned, unsigned, uint16_t>, 1> sites;
    std::set<uint16_t> values;
    bool scan = false, numeric = false, rejected = false;
  };
  DenseMap<Value, Parameter> parameters;
  module.walk([&](Scan scan) {
    if (auto key = formal(scan.getValue()))
      parameters[key].scan = true;
  });
  module.walk([&](func::CallOp call) {
    auto target = symbols.lookup<func::FuncOp>(call.getCallee());
    if (!target || target.isExternal())
      return;
    for (auto [arg, param] :
         llvm::zip(call.getOperands(), target.getArguments())) {
      auto constant = arg.getDefiningOp<arith::ConstantIntOp>();
      if (!constant) {
        if (auto wrapper = formal(arg))
          parameters[param].wrappers.push_back(wrapper);
        continue;
      }
      auto index = constant->getAttrOfType<IntegerAttr>("z.operand");
      auto loc = dyn_cast<FileLineColLoc>(constant->getLoc());
      uint16_t word = constant.value();
      if (!word || !index || !loc || call.getLoc() != loc)
        continue;
      auto &p = parameters[param];
      auto use = role(arg);
      p.rejected |=
          !solution.packedRoutines.contains(word) || use == CallbackUse::Other;
      p.numeric |= use == CallbackUse::Numeric;
      p.sites.emplace_back(loc.getLine(), index.getInt(), word);
    }
  });

  // A scan can compare routine words as raw numbers. Establish its keys
  // before rejecting numeric parameters, including through wrapper cycles.
  SmallVector<Value> work;
  for (auto &[arg, p] : parameters)
    if (p.scan)
      work.push_back(arg);
  while (!work.empty()) {
    auto arg = work.pop_back_val();
    for (Value wrapper : parameters.find(arg)->second.wrappers) {
      auto it = parameters.find(wrapper);
      if (it != parameters.end() && !it->second.rejected && !it->second.scan) {
        it->second.scan = true;
        work.push_back(wrapper);
      }
    }
  }

  SmallVector<std::pair<Value, uint16_t>> pending;
  for (auto &[arg, p] : parameters) {
    p.rejected |= p.numeric && !p.scan;
    if (!p.rejected)
      for (auto site : p.sites)
        pending.emplace_back(arg, std::get<2>(site));
  }
  while (!pending.empty()) {
    auto [arg, value] = pending.pop_back_val();
    auto it = parameters.find(arg);
    if (it == parameters.end() || it->second.rejected ||
        !it->second.values.insert(value).second)
      continue;
    for (Value wrapper : it->second.wrappers)
      pending.emplace_back(wrapper, value);
  }
  for (auto fn : module.getOps<func::FuncOp>())
    for (auto arg : fn.getArguments()) {
      auto it = parameters.find(arg);
      if (it == parameters.end())
        continue;
      auto &p = it->second;
      if (p.sites.empty() || p.values.size() < 2)
        continue;
      auto &group = out.callbacks.emplace_back();
      group.sites.append(p.sites);
      llvm::append_range(group.witnesses, p.values);
    }
}
} // namespace z

#endif
