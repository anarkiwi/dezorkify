"""Break the lift to p-code, its analysis, the facts, the idioms or ZAP in one place at a time.

It lists the tests that notice.

Run it from the root of a clean checkout, with the names of changes or files, or with none for all.
Changes of the plugin need what `tests/mlir.rs` needs, and LLVM to build it to `Z_PLUGIN`. Each file
is as before when it ends. A change that no test notices, or that no longer fits the code, gives
exit status 1.
"""

# Most of it is the list of changes.
# pylint: disable=too-many-lines

import os
import signal
import subprocess
import sys
from pathlib import Path

LIFT = Path("src/pcode.rs")
SHOW = Path("src/pcode/show.rs")
ANALYSIS = Path("mlir/analyze.cpp")
SETS = Path("mlir/any.cpp")
OBJECTS = Path("mlir/objects.cpp")
ENDS = Path("mlir/ends.cpp")
BASIS = Path("mlir/basis.cpp")
LOOPS = Path("mlir/loops.cpp")
EQUAL = Path("mlir/equal.cpp")
DIALECT = Path("mlir/z.cpp")
DESCENT = Path("src/descend.rs")
AUDIT = Path("src/audit.rs")
READER = Path("src/facts.rs")
WRITER = Path("mlir/facts.cpp")
FLOW = Path("src/idioms/flow.rs")
WHOLE = Path("src/idioms/whole.rs")
WORDS = Path("src/idioms/words.rs")
EXITS = Path("src/idioms/exits.rs")
LINES = Path("src/idioms/lines.rs")
GRAMMAR = Path("src/idioms/grammar.rs")
TYPED = Path("src/idioms/typed.rs")
ZAP = Path("src/zap.rs")
SHOWN = Path("src/zap/shown.rs")
TESTS = "cargo test --release --locked --test pcode -- --include-ignored".split()
LISTING_TESTS = "cargo test --release --locked --test audit --test decode".split()
READER_TESTS = "cargo test --release --locked --test facts".split()
IDIOM_TESTS = (
    "cargo test --release --locked --test idioms --test grammar --test parser --no-fail-fast"
).split()
ZAP_TESTS = "cargo test --release --locked --test zap -- --include-ignored".split()
# A broken analysis can go on for ever.
SECONDS = 600
PLUGIN_TESTS = "cargo test --release --locked --features mlir --test mlir".split()

# What is wrong then, the file, the code, and what replaces it.
CHANGES = [
    ("jl has no sign", LIFT, '"slt", a, b)', '"ule", a, b)'),
    ("inc_chk tests for less", LIFT, '(1, "sgt")', '(1, "slt")'),
    ("div swaps its operands", LIFT, 'z.div %{}, %{}", a, b', 'z.div %{}, %{}", b, a'),
    ("log_shift keeps the sign", LIFT, "z.lsh %", "z.ash %"),
    ("scan_table looks at bytes", LIFT, "0x82", "0x02"),
    ("loadw doubles the base", LIFT, 'z.loadw %{}[%{}]", a, b', 'z.loadw %{}[%{}]", b, a'),
    ("absent arguments are 0", LIFT, "|&n| Const(n))", "|_| Const(0))"),
    ("a timer ends on 0", LIFT, 'ended = self.compare("ne"', 'ended = self.compare("eq"'),
    ("print_table has no height", LIFT, "or(2, 1)", "or(2, 0)"),
    ("get_cursor writes nothing", LIFT, "GetCursor | PictureData", "PictureData"),
    (
        "a name has two bytes",
        LIFT,
        "Const(n) if n as u8 >= 16 => self.give",
        "Const(n) if n >= 16 => self.give",
    ),
    ("the number of arguments is lost", LIFT, "given == all.len()", "given <= 7"),
    ("branches go the other way", LIFT, "match branch.when", "match !branch.when"),
    (
        "push_stack leaves the count",
        LIFT,
        '%{}, %{} : i16", free, Const(1));\n                        act!',
        '%{}, %{} : i16", free, Const(0));\n                        act!',
    ),
    (
        "pull leaves the value",
        LIFT,
        "let value = self.pop();\n                self.assign",
        "let value = self.load(Const(0));\n                self.assign",
    ),
    ("throw swaps its operands", LIFT, "self.list(&[a, b])", "self.list(&[b, a])"),
    ("jumps by a value are too far", LIFT, "insn.next - 2", "insn.next"),
    ("later locals are 0", SHOW, "text.constant(value)", "text.constant(0)"),
    ("edges move nothing", SHOW, "self.depth.saturating_sub(depth)", "0"),
    ("the first depth stays", SHOW, "depth < depths[to]", "depths[to] == usize::MAX"),
    ("a peek needs nothing", SHOW, "after.max(1)", "after"),
    ("one value is dropped", SHOW, "before - usize::from(*count)", "before - 1"),
    ("the main routine has no name", DESCENT, "decoded.head(decoder, &data);", ""),
    ("any byte is the main header", DESCENT, "header == Ok((pc, 0)) && ", ""),
    (
        "the main header needs no name",
        DESCENT,
        "packed.is_some_and(named)",
        "packed.is_some_and(|n| named(n) || n > 0)",
    ),
    (
        "no chain of texts is found",
        DESCENT,
        "if settled.texts.len() > known {",
        "if false {",
    ),
    (
        "routines that fill a gap are text",
        AUDIT,
        "has(Kind::Routine) && has(Kind::Unexplained)",
        "has(Kind::Routine)",
    ),
    ("a chain of texts can go too far", AUDIT, "(from == limit).then_some", "true.then_some"),
    (
        "a chain has any characters",
        AUDIT,
        "if !self.is_text(from) {\n                return None;",
        "if false {\n                return None;",
    ),
    ("a routine that is called is text", AUDIT, "routines[inside].iter().any(is_called)", "false"),
    ("code from outside is text", AUDIT, "|| routines[..first].iter().any(goes_in)", ""),
    (
        "a write is always one",
        ANALYSIS,
        "*any = edge.callee->kept ? sets.join",
        "*any = false ? sets.join",
    ),
    (
        "a write is never sure",
        ANALYSIS,
        "*any = edge.callee->kept ? sets.join",
        "*any = true ? sets.join",
    ),
    (
        "no return is waited for",
        ANALYSIS,
        "Any back = read(to.result).any;\n    result",
        "Any back = to.result.any;\n    result",
    ),
    (
        "a callee knows no global",
        ANALYSIS,
        "case Edge::Into:\n",
        "case Edge::Into:\n    value = sets.all;\n",
    ),
    (
        "an open dispatch calls nothing",
        ANALYSIS,
        "  if (gate) {\n    auto last",
        "  if (false) {\n    auto last",
    ),
    ("no dispatch goes to 0", ANALYSIS, "any->contains(0));\n}", "false);\n}"),
    ("absent arguments are given", ANALYSIS, "if (n >= gate->fewest)", "if (false)"),
    (
        "a throw changes nothing",
        ANALYSIS,
        "    written = value;\n    kept = false;",
        "    kept = false;",
    ),
    (
        "a test holds on the other edge",
        ANALYSIS,
        "fork.getTrueDest() == block",
        "fork.getTrueDest() != block",
    ),
    ("a test has one direction", ANALYSIS, "swapped(how), lhs)", "how, lhs)"),
    ("more is one too much", ANALYSIS, "other->low + 1, z::Most", "other->low + 2, z::Most"),
    (
        "a write leaves the old value",
        ANALYSIS,
        "else if (!same || (version->same",
        "else if (!same)\n    same = version->same;\n  else if ((version->same",
    ),
    ("a call leaves the old value", ANALYSIS, "if (!edge.callee->written)\n      same", "same"),
    (
        "a write that the text does not say is lost",
        ANALYSIS,
        "for (Version *from : {version, stray[op.getVariable()]})",
        "for (Version *from : {version})",
    ),
    (
        "one of two variables is surely written",
        ANALYSIS,
        "few.size() == 1);",
        "true);",
    ),
    ("what a write can leave is lost", ANALYSIS, "isFirst(op, replaced))", "false)"),
    ("writes that are found get no place", ANALYSIS, "strays != analyzer.found() &&", "false &&"),
    (
        "a dispatch writes nothing that the text says",
        ANALYSIS,
        "made = dispatched;",
        "made.first = dispatched.first;",
    ),
    ("joined tests are forgotten", ANALYSIS, "joins[to] |= all;", ";"),
    (
        "a global that a routine does not touch is not known",
        ANALYSIS,
        "passInto(now, callee);",
        ";",
    ),
    (
        "one operation answers for all",
        ANALYSIS,
        "operand.set(scratch.addArgument(type, op->getLoc()));",
        "(void)operand;",
    ),
    ("no store goes too far", ANALYSIS, "if (single || !staysApart(op, base))", "if (false)"),
    ("an assumption has no name", ANALYSIS, "reasons.push_back(name);", "(void)name;"),
    ("what is printed goes nowhere", ANALYSIS, "    if (toMemory)", "    if (false)"),
    ("dynamic memory stays", ANALYSIS, "span.low >= dynamicEnd", "span.low >= 0"),
    (
        "nothing is widened",
        ANALYSIS,
        "before[n] = sets.widen(before[n], in[n], limits, down, up);",
        "before[n] = sets.join(before[n], in[n]);",
    ),
    ("no test limits a cycle", ANALYSIS, "llvm::for_each(all->numbers, bound);", ""),
    ("no value limits a cycle", ANALYSIS, "bound(any->low), bound(any->high);", "(void)any;"),
    (
        "a test does not limit what is widened",
        ANALYSIS,
        "in[n] = tested(before[n], op->getOperand(n));",
        "in[n] = before[n];",
    ),
    (
        "no copy has the bounds of its source",
        ANALYSIS,
        "to->sources->insert(whole->begin(), whole->end());",
        ";",
    ),
    (
        "a load has no bounds",
        ANALYSIS,
        "(isPure(op) || isa<InferIntRangeInterface>(op)))",
        "isPure(op))",
    ),
    ("a step down is one up", ANALYSIS, "down = in[1 - n]->low < 0;", "down = true;"),
    (
        "the layout of objects stays",
        ANALYSIS,
        "if (objects->isShape(span.low, span.last()))",
        "if (false)",
    ),
    ("no fact needs the layout", ANALYSIS, "set(&Program::shaped);", ""),
    (
        "what is written to a property is lost",
        ANALYSIS,
        "sets.join(made, read(properties[number]).any)",
        "made",
    ),
    ("a part of a property is all of it", ANALYSIS, "other ? sets.all : value", "value"),
    (
        "a property is in no cycle",
        ANALYSIS,
        "node(set.getValue())->far.push_back(place);\n        });\n      } else if (isa<z::Storeb",
        "(void)place;\n        });\n      } else if (isa<z::Storeb",
    ),
    (
        "a table has nothing of the file",
        ANALYSIS,
        "Any made = content->file;",
        "Any made = nullptr;",
    ),
    (
        "what is written to a table is lost",
        ANALYSIS,
        "read(cells.written[span.key()]).any",
        "nullptr",
    ),
    (
        "a property has no writes at its address",
        ANALYSIS,
        "sets.low(read(properties[number]).any,",
        "sets.low(nullptr,",
    ),
    ("the header is a table", ANALYSIS, "span.low >= HeaderBytes", "span.low >= 0"),
    (
        "a global with a number is in a table",
        ANALYSIS,
        "named.find_first_in(at, last + 1) >= 0",
        "false",
    ),
    ("the extension of the header stays", ANALYSIS, "(extension && last", "(false && last"),
    ("attributes are in a table", ANALYSIS, "objects->isEntry(at, last)", "false"),
    ("a part of a property is in a table", ANALYSIS, "if (!cells.empty() &&", "if (false &&"),
    (
        "a store to a global is in no table",
        ANALYSIS,
        "write(address(base, index), value);\n      return",
        "return",
    ),
    ("a high byte is a low one", ANALYSIS, "by == span.width - 1;", "by >= 0;"),
    ("a low byte can be anything", ANALYSIS, "by == span.width - 1;", "false;"),
    ("words overlap only from their start", ANALYSIS, "int by = 1 - width;", "int by = 0;"),
    ("a search goes on after a lesser number", OBJECTS, "if (number < before) {", "if (true) {"),
    ("steps have nothing in common", ANALYSIS, "std::gcd(step, span.step)", "1"),
    ("a store to a range is lost", ANALYSIS, "write(*where, value);", "(void)value;"),
    ("a range is written on its way", ANALYSIS, "if (!single && defer())", "if (false)"),
    (
        "a watched place is written on its way",
        ANALYSIS,
        "where->last())) || defer())",
        "where->last())))",
    ),
    (
        "a base is apart from its own place",
        ANALYSIS,
        "change({uint16_t(address), uint16_t(address), 0, 1}, sets.all);",
        "(void)address;",
    ),
    (
        "a base is in all watched places",
        ANALYSIS,
        "change({uint16_t(address), uint16_t(address), 0, 1}, sets.all);",
        "change({0, UINT16_MAX, 1, 1}, sets.all);",
    ),
    ("cells that are read later are apart", ANALYSIS, "if (changed)\n    spread.clear();", ""),
    (
        "a copy has the size that it can say",
        ANALYSIS,
        "bool open = sets.with(sizes",
        "bool open = false && sets.with(sizes",
    ),
    ("a clear writes anything", ANALYSIS, "clears ? sets.of(0)", "clears ? sets.all"),
    (
        "a copy says nothing of its source",
        ANALYSIS,
        "load(op, 0, in[0], cells, width);",
        "sets.all;",
    ),
    (
        "a copy forwards keeps words whole",
        ANALYSIS,
        "isEven && (clears || sizes->low >= 0)",
        "isEven",
    ),
    (
        "a size is a number of words",
        ANALYSIS,
        "sizes->low % 2 == 0 && sizes->stride % 2 == 0;",
        "true;",
    ),
    (
        "a copy always writes",
        ANALYSIS,
        "sure && sizes->low == sizes->high",
        "sure",
    ),
    (
        "a copy that can be a clear is none",
        ANALYSIS,
        "write(0, in[0], !to);",
        "write(0, in[0], true);",
    ),
    (
        "the high byte is the low one",
        ANALYSIS,
        "isHigh ? sets.high(value)",
        "isHigh ? sets.low(value, 1)",
    ),
    ("a range of numbers is all variables", ANALYSIS, "in[0]->contains(n);", "true;"),
    (
        "a number that is not known is that of no global",
        ANALYSIS,
        "if (can.find_first_unset_in(FirstGlobal, VariableCount) < 0 &&\n"
        "            assume(op, Named))",
        "if (few.empty())",
    ),
    ("a write that goes too far is lost", ANALYSIS, "    if (hit)\n", "    if (false)\n"),
    (
        "a cell has one owner",
        ANALYSIS,
        "hit = bytes.find_first_in(at, at + width) >= 0;",
        "hit = shares(owners);",
    ),
    (
        "a base is in all of its tables",
        ANALYSIS,
        "return own ? sets.of(base->low)->from : from;",
        "return from;",
    ),
    (
        "other code writes to no table",
        ANALYSIS,
        "set(&Program::shapeless);\n    loseTables();",
        "set(&Program::shapeless);",
    ),
    (
        "an address that is not known has no table",
        ANALYSIS,
        "      write(all, sets.all);",
        "      (void)all;",
    ),
    (
        "each number is that of a property with data",
        OBJECTS,
        "number > 0 && number <= defaults;",
        "true;",
    ),
    (
        "attributes need no objects",
        ANALYSIS,
        "if (!*objects || (isa",
        "if (false || (isa",
    ),
    (
        "a property has its place without a layout",
        ANALYSIS,
        "             !hasObjects(op)))\n          loseTables();",
        "             false))\n          loseTables();",
    ),
    (
        "a stream is in no table",
        ANALYSIS,
        "writeFrom(op, origin(base, operand(1)->from));",
        "(void)base;",
    ),
    (
        "a stream can go nowhere",
        ANALYSIS,
        "set(&Program::printsToMemory);\n      loseTables();",
        "set(&Program::printsToMemory);",
    ),
    ("a word of a line has one byte", ANALYSIS, "1 + part * count->high", "1 + count->high"),
    (
        "a buffer has the room that it can say",
        ANALYSIS,
        "bool open = sets.with(count",
        "bool open = false && sets.with(count",
    ),
    (
        "no write says what it is apart from",
        ANALYSIS,
        "note(written, op, which, from);\n    writeFrom(op, own);",
        "writeFrom(op, own);",
    ),
    (
        "no load says what it rests on",
        ANALYSIS,
        "if (rests && fact(made) != fact(other))\n    note(origins, op, which, from);",
        "",
    ),
    (
        "a counter in a property has no address",
        ANALYSIS,
        "node(&place)->far.push_back(node(&read));",
        "",
    ),
    ("a property has no default", OBJECTS, "cell = places.lookup({0, number});", "return;"),
    ("a byte has two", OBJECTS, "sets.low(value, cell->size)", "value"),
    (
        "only the first part of a sum is an address",
        ANALYSIS,
        "from = sets.joinFrom(operands[0]->from, operands[1]->from);",
        "from = operands[0]->from;",
    ),
    (
        "a table can start at a global",
        ANALYSIS,
        "llvm::none_of(base->from->few, one) && assume(op, Bounds)",
        "assume(op, Bounds)",
    ),
    (
        "a join has no address",
        SETS,
        "Any from = joinFrom(a->from, b->from);",
        "Any from = nullptr;",
    ),
    ("no set of routines is known", SETS, "}) <= int(Few))", "}) < 0)"),
    ("each set is one of routines", SETS, "}) <= int(Few))", "}) >= 0)"),
    (
        "all dispatches share a gate",
        ANALYSIS,
        "gatesByTargets[targets.vec()]",
        "gatesByTargets[targets.take_front(0).vec()]",
    ),
    ("a gate leads to the first routine", ANALYSIS, "gate->targets.set(target);", "break;"),
    ("no dispatch is open", ANALYSIS, "told.complete = !open;", "told.complete = true;"),
    (
        "a dispatch has no targets",
        ANALYSIS,
        "told.targets = std::move(all);",
        "",
    ),
    (
        "memory brings all tests together",
        ANALYSIS,
        "hubs.contains(key) ? 0 : node->copies",
        "node->copies",
    ),
    (
        "a table at a constant address is in no cycle",
        ANALYSIS,
        "copy(node(&tables[base.getZExtValue()]), node(op->getResult(0)));",
        ";",
    ),
    ("an operand has no bounds", ANALYSIS, "            bound(by);\n", "            (void)by;\n"),
    ("some data has no end", ANALYSIS, "high = end - width;", "high = UINT16_MAX;"),
    (
        "an index has no stride",
        ANALYSIS,
        "low += ((at - low) % step + step) % step;",
        "",
    ),
    (
        "an access is from the start of any data",
        ANALYSIS,
        "data = objects->startingAt(address - z::DataOf, at);",
        "(void)at;",
    ),
    (
        "an address in some data is of another table",
        ANALYSIS,
        "return a == b || isIn(a, b) || isIn(b, a);",
        "return a == b;",
    ),
    (
        "nothing goes to the data of a watched property",
        ANALYSIS,
        "all.properties.test(address - z::DataOf);",
        "false;",
    ),
    (
        "nothing is assumed of an access to some data",
        ANALYSIS,
        "assume(op, from->low >= z::DataOf ? Bounds : Next);",
        "(from->low >= z::DataOf || assume(op, Next));",
    ),
    ("the ends of tables are not used", ANALYSIS, "limits = &*ends;", ""),
    ("a load of a range does not wait", ANALYSIS, "span.step && hasCells(span)", "false"),
    (
        "counters bound each other",
        ANALYSIS,
        "    for (Value value : limits->values)\n      node(value)",
        "    for (Value value : ArrayRef<Value>())\n      node(value)",
    ),
    (
        "a base that can be 0 is always in a table",
        ANALYSIS,
        "parts.empty() && base->contains(0)",
        "false",
    ),
    (
        "anything that is written leaves the globals",
        ANALYSIS,
        "      loose.held.set(variable);\n",
        "",
    ),
    (
        "a routine does not say that it writes anything",
        ANALYSIS,
        "      loose.written.set(variable);\n",
        "",
    ),
    ("what a block writes is lost in the next", ANALYSIS, "grow(there.held, rest) |", "false |"),
    (
        "a way does not say that anything was written",
        ANALYSIS,
        "grow(there.written, loose.written)",
        "false",
    ),
    ("where ways meet all is as it was", ANALYSIS, "    loosen(links[op], before);\n", ""),
    (
        "a routine that is called has what was set before",
        ANALYSIS,
        "      if (before[n] && to.entry[n])\n        join(to.entry[n], sets.all, nullptr, true);",
        "      if (before[n] && to.entry[n])\n        ;",
    ),
    ("a call sets what is not written there", ANALYSIS, ", to.exit[n]->kept)", ", false)"),
    (
        "a call does not write what it has no version of",
        ANALYSIS,
        "      loose.written |= to.looseOut;\n",
        "",
    ),
    ("a set leaves a global loose", ANALYSIS, "    loose.held.reset(replaced->variable);", "    ;"),
    (
        "a call leaves what it sets loose",
        ANALYSIS,
        "        loose.held.reset(link.to->variable);",
        "        ;",
    ),
    (
        "a routine that ends leaves its globals as they were",
        ANALYSIS,
        "        loosen(links[op], loose.held);\n",
        "",
    ),
    (
        "a value that is thrown leaves the globals as they were",
        ANALYSIS,
        "            if (exit && loose.held[exit->variable])",
        "            if (false)",
    ),
    (
        "a gate does not write what it has no version of",
        ANALYSIS,
        "          change(gate->result, grow(gate->looseOut, to.looseOut));\n",
        "          ;\n",
    ),
    (
        "a global is not loose in the facts",
        ANALYSIS,
        "looseAt[order.lookup(&block)].held[n]",
        "false",
    ),
    (
        "a global that nothing touches is not loose",
        ANALYSIS,
        "if (callee.looseIn[n])",
        "if (false)",
    ),
    (
        "callers do not hear that a routine writes anything",
        ANALYSIS,
        "change(own.result, grow(own.looseOut, left));",
        "grow(own.looseOut, left);",
    ),
    (
        "callers do not hear that a gate writes anything",
        ANALYSIS,
        "change(gate->result, grow(gate->looseOut, to.looseOut));",
        "grow(gate->looseOut, to.looseOut);",
    ),
    (
        "callers do not hear that a routine can leave a global as it was",
        ANALYSIS,
        "(look(to.exit[n]), to.exit[n]->kept)",
        "to.exit[n]->kept",
    ),
    (
        "an effect is applied only the first time",
        ANALYSIS,
        "  bool known = from && from != sets.anywhere;\n",
        "  bool known = from && from != sets.anywhere;\n  if (!isFirst(op, &spread)) return;\n",
    ),
    (
        "a run goes on without another visit",
        ANALYSIS,
        "  visitAll([&](unsigned place) { again(place); });\n",
        "",
    ),
    ("a run goes on from the one before", ANALYSIS, "      analyzer.restore(state);\n", ""),
    (
        "a run that knows nothing takes no fact away",
        ANALYSIS,
        "        needs.lookAtNothing();",
        "        ;",
    ),
    ("assumptions after the last fact of a block are lost", ANALYSIS, " && !told.live)", ")"),
    ("a word goes on after the end of memory", ANALYSIS, ".last() > UINT16_MAX;", ".last() < 0;"),
    ("a run ends after one sweep", ANALYSIS, "if (waiting.any())\n      continue;", ""),
    ("no gate is left", ANALYSIS, "again(gate->enters + 1);", ";"),
    ("a test that is known goes both ways", ANALYSIS, "if (only && to != only)", "if (false)"),
    ("an end holds for the header", ANALYSIS, " || z::canBeHeader(base)", ""),
    ("a scan has no size", ENDS, "m_Constant()) &&", "m_Constant()) && false &&"),
    ("null leaves its table", ENDS, "if (number >= 0 && number < 64)\n      return true;", ""),
    ("an end can open a dispatch", ANALYSIS, "return whole.contains(op);", "return false;"),
    (
        "an end holds for a base from elsewhere",
        ANALYSIS,
        "return all ? tables : ArrayRef<z::End>();",
        "return tables;",
    ),
    (
        "a store goes past the end of its table",
        ANALYSIS,
        "from && (from->low >= z::DataOf || span(base, index, width).has_value());",
        "from && from->low >= z::DataOf;",
    ),
    (
        "an end needs no NEXT",
        ANALYSIS,
        "assume(op, from->low >= z::DataOf ? Bounds : Next);",
        "(from->low < z::DataOf || assume(op, Bounds));",
    ),
    (
        "without NEXT tables have ends",
        ANALYSIS,
        "if (!options.assumed.contains(Next))\n      ends.emplace();",
        "",
    ),
    (
        "a length can change",
        ANALYSIS,
        "if (address < dynamicEnd || address + width > staticEnd)",
        "if (address + width > staticEnd)",
    ),
    ("the globals bound no table", ANALYSIS, "bounds.insert({globals, lastGlobal});", ""),
    (
        "the operation that is open has ends",
        ENDS,
        "if (access.open || ",
        "if (",
    ),
    ("a table that is left keeps its end", ENDS, "table->open = true;", "(void)table;"),
    (
        "a pointer that is stepped starts tables",
        ENDS,
        "(isStart ? user.own : user.stepped)",
        "(isStart || true ? user.own : user.stepped)",
    ),
    (
        "a view starts a table",
        ENDS,
        "if (!last || start >= last->end.least)",
        "if (true)",
    ),
    ("an open index has one number", ENDS, "return low + stride;", "return low;"),
    (
        "a record has no size",
        ENDS,
        "stride = std::max<int>(stride, std::abs(by.getSExtValue()));",
        "(void)by;",
    ),
    (
        "no table ends at the next",
        ENDS,
        "limit(next->first, EndKind::Next)",
        "limit(0, EndKind::Next)",
    ),
    ("no table has a length", ENDS, "tables[start].limit(end, EndKind::Length);", ";"),
    (
        "any first word is a length",
        ENDS,
        "if (!most)\n    return 0;\n  return start",
        "if (!most)\n    most = limit.of(index, user.op->getBlock()), most = 7;\n  return start",
    ),
    (
        "a length is the last index in a test for less",
        ENDS,
        "most->first -= how == Is::slt;",
        ";",
    ),
    (
        "a count has fields of one byte",
        ENDS,
        "*most * int(form.getZExtValue() & 127)",
        "*most",
    ),
    ("a loop up has a bound", ENDS, "return added > 0 ? Most()", "return false ? Most()"),
    (
        "what stays in its table by its range has an end",
        ENDS,
        "(!numbers.empty() && llvm::all_of(numbers, stays)) ||",
        "",
    ),
    ("no index is shared", ENDS, "table->limit(end, EndKind::Family);", "(void)table;"),
    (
        "a family has members that are read further",
        ENDS,
        "return one.second >= one.first->end.least;",
        "return true;",
    ),
    (
        "records are in a family",
        ENDS,
        "index.root && !index.root.getDefiningOp<arith::MulIOp>()",
        "index.root",
    ),
    (
        "what reads past the end of memory has an end",
        ENDS,
        "bool wraps() const { return end.least > 1 << 16; }",
        "bool wraps() const { return false; }",
    ),
    (
        "a load of no data gives anything",
        ANALYSIS,
        "if (!made || fact(made) != fact(other))",
        "made = made ? made : other;\n    if (fact(made) != fact(other))",
    ),
    (
        "the address of a property is like other numbers",
        ANALYSIS,
        "addresses.insert(int16_t(data.address));",
        "(void)data;",
    ),
    (
        "a property has the address of its data",
        OBJECTS,
        "exists ? sets.of(DataOf + number, nullptr) : nullptr",
        "nullptr",
    ),
    (
        "no write to some data says where it stays",
        ANALYSIS,
        "if (!inside->proven && from->low >= z::DataOf)\n      note(written, op, which, from);",
        "",
    ),
    (
        "no load of some data says where it stays",
        ANALYSIS,
        "if (!made || fact(made) != fact(other))\n      note(origins, op, which, from);",
        "",
    ),
    (
        "an operand that is absent is noted",
        ANALYSIS,
        "if (!writing || which >= op->getNumOperands())",
        "if (!writing)",
    ),
    (
        "a value that depends on itself is run",
        LOOPS,
        "Any any = values[value] = facts.known(value);",
        "Any any = facts.known(value);",
    ),
    (
        "a merge before a loop is of the same time",
        LOOPS,
        "if (!dominance.properlyDominates(header, block))\n        return any;",
        "",
    ),
    ("a merge in a turn takes all edges", LOOPS, "if (reaches(edge, fork))", ""),
    (
        "a turn goes both ways",
        LOOPS,
        "return test && test->contains(edge.second == 0);",
        "return test;",
    ),
    (
        "only the test at the end of a turn counts",
        LOOPS,
        "if (!takes(edgesTo(block).front()))\n          return false;",
        "(void)block;",
    ),
    ("a test before a loop does not count", LOOPS, "edge, nullptr);", "edge, edge.first);"),
    (
        "a loop runs from one value",
        LOOPS,
        "else if (!matchPattern(value, m_Constant()))",
        "else if (!matchPattern(value, m_Constant()) && starts.empty())",
    ),
    (
        "a run is made only once",
        ANALYSIS,
        "return read(stateOf(value)).value(); };",
        "return stateOf(value).value(); };",
    ),
    (
        "no loop starts without its root",
        LOOPS,
        "if (all && all->few.empty()) {",
        "if (!all || all->few.empty()) {",
    ),
    (
        "a loop has one turn less",
        LOOPS,
        "tuples.size() == Sets::Few",
        "tuples.size() + 1 == Sets::Few",
    ),
    ("a loop has one turn more", LOOPS, "tuples.size() == Sets::Few", "tuples.size() > Sets::Few"),
    ("one of several numbers is told", LOOPS, "tuple[n]->low != tuple[n]->high", "false"),
    (
        "nothing is told if one argument is not",
        LOOPS,
        "run(root, sets, facts, open);",
        "found;",
    ),
    (
        "a run comes from no table",
        LOOPS,
        "sets.of(number, all->from)",
        "sets.of(number, nullptr)",
    ),
    ("a run reads what can change", ANALYSIS, "one && isFixed(span)", "one"),
    ("a run reads one of some addresses", ANALYSIS, "one && isFixed(span)", "isFixed(span)"),
    (
        "a run widens",
        ANALYSIS,
        "return this->compute(op, in, false);",
        "return this->compute(op, in, true);",
    ),
    (
        "the pointers of a run are no addresses",
        ANALYSIS,
        "sets.addAddress(tuple[n]->low);",
        "(void)at;",
    ),
    (
        "all numbers of a run are addresses",
        ANALYSIS,
        "isFixed({at, at, 0, 1}))",
        "at || !at)",
    ),
    (
        "known addresses are a range",
        ANALYSIS,
        "for (int number : any->all())\n      made",
        "for (int number : any->few)\n      made",
    ),
    (
        "what comes over the edges counts too",
        ANALYSIS,
        "Any value() const { return run.value_or(any); }",
        "Any value() const { return any; }",
    ),
    (
        "a write between two reads is nothing",
        EQUAL,
        "version = ++versions;\n        continue;",
        "continue;",
    ),
    ("a write on one of two ways is nothing", EQUAL, "joins.contains(block)", "false"),
    (
        "reads with any operands are equal",
        EQUAL,
        "key.second.push_back(first(operand).getAsOpaquePointer());",
        "(void)operand;",
    ),
    (
        "equal operands have to be the same",
        EQUAL,
        "first(operand).getAsOpaquePointer()",
        "operand.getAsOpaquePointer()",
    ),
    (
        "a test of a property says nothing of its object",
        ANALYSIS,
        "get && first(get.getObject()) == first(value)",
        "false && get",
    ),
    ("what a test of a property needs is not asked", ANALYSIS, "mayAssume(op, Tables);", "true;"),
    (
        "a global that an object is read from is not tested",
        ANALYSIS,
        "(isa<z::Prop>(user) &&",
        "(false &&",
    ),
    ("what is written passes no test", OBJECTS, "object ? written : nullptr", "nullptr"),
    ("0 has what is written", OBJECTS, "object ? written : nullptr", "written"),
    (
        "the name of an object names routines",
        ANALYSIS,
        "objects->isOther(address, address + 1)",
        "false",
    ),
    ("no fact needs what it is not found without", BASIS, "missing[at] |= bit;", ""),
    ("a block that a run does not reach has facts", BASIS, "found.live && !holds", "!holds"),
    (
        "a dead block is reached",
        BASIS,
        'if (name == "z.never")\n      return false;',
        'if (name == "z.never")\n      return true;',
    ),
    ("one of two assumptions is not needed", BASIS, "lacks & Proven ?", "lacks & ~Proven ?"),
    ("FOUND is needed by nothing", BASIS, "Proven | (lacks & least)", "Proven"),
    (
        "a range has any stride",
        BASIS,
        "in(range.getHigh()) &&\n           in(range.getLow() + range.getStride())",
        "in(range.getHigh())",
    ),
    (
        "a range has any end",
        BASIS,
        "in(range.getLow()) && in(range.getHigh())",
        "in(range.getLow())",
    ),
    (
        "a range is in a few of its numbers",
        BASIS,
        "if (!in(n))\n      return false;",
        "if (in(n))\n      return true;",
    ),
    (
        "an open dispatch has the same targets",
        BASIS,
        "(found.complete && llvm::all_of",
        "(llvm::all_of",
    ),
    (
        "more targets are the same",
        BASIS,
        "return llvm::is_contained(dispatch.getTargets(), one);",
        "return true;",
    ),
    (
        "the globals need nothing",
        BASIS,
        ".push_back(lacks & Proven ?",
        '.push_back(name == "z.globals" ? Proven : lacks & Proven ?',
    ),
    (
        "a run has the assumption that it is without",
        ANALYSIS,
        "name == Found : name != what",
        "name == Found : true",
    ),
    ("the least run assumes all", ANALYSIS, "name == Found : name != what", "true : name != what"),
    ("a table can end before it starts", READER, "table.start < table.end", "true"),
    (
        "the file has another end",
        WRITER,
        'to.attribute("end", end.getEnd());',
        'to.attribute("end", end.getMost());',
    ),
    ("the facts of any story are read", READER, "file.story.sha256 != story.sha256()", "false"),
    ("any major version is read", READER, "version[0] != VERSION[0]", "false"),
    ("additions are dropped in silence", READER, "|| unknown.is_empty(), ||", "|| true, ||"),
    (
        "additions to a fact have no name",
        READER,
        '.chain(names("facts.", self.facts.iter().map(|f| &f.others)))',
        "",
    ),
    ("a global changes one block late", READER, "pair[0] <= block", "pair[0] < block.max(1)"),
    ("an instruction is at the one before", READER, "place(n).pc < pc", "place(n).pc + 1 < pc"),
    ("numbers have no order", READER, "good && ascends(all.iter()), wrong", "good, wrong"),
    ("a value can be the data of a property", READER, "<= i16::MAX.into()", "<= i32::MAX"),
    (
        "a block changes back in time",
        READER,
        "&& ascends(pairs.iter().map(|pair| pair[0]))",
        "",
    ),
    (
        "the rest of a block is reached",
        WRITER,
        "bool never = false;\n  std::optional<int> why;\n  for (Operation &op : block) {",
        "for (Operation &op : block) {\n    bool never = false;\n    std::optional<int> why;",
    ),
    (
        "the globals at a constant are lost",
        WRITER,
        "globals = all;",
        "globals = op.hasTrait<OpTrait::ConstantLike>() ? ArrayAttr() : all;",
    ),
    (
        "a result needs what an operand does",
        WRITER,
        'list("z.out", op.getNumOperands())',
        'list("z.out", 0)',
    ),
    ("what can be anything needs something", WRITER, "bits.reset();", ";"),
    ("equal values share their needs", WRITER, "{any, bits.value_or(-1)}", "{any, -1}"),
    (
        "a global keeps its first value",
        WRITER,
        "columns[n].empty() || columns[n].back().second != number",
        "columns[n].empty()",
    ),
    (
        "targets need what a result does",
        WRITER,
        "bitsAt(bits, op.getNumOperands() + op.getNumResults())",
        "bitsAt(bits, op.getNumOperands())",
    ),
    ("an open dispatch goes nowhere", WRITER, "dispatch && dispatch.getComplete()", "dispatch"),
    (
        "constants count as operations",
        WRITER,
        "if (op.hasTrait<OpTrait::ConstantLike>())\n      continue;",
        "",
    ),
    (
        "any location is an address",
        WRITER,
        '!location || location.getFilename() != "story"',
        "!location",
    ),
    ("a join keeps the first bound", SETS, "std::max(a->high, b->high)", "a->high"),
    (
        "a quotient has the wrong corner",
        DIALECT,
        "isNegative() ? in[1].smin()",
        "isNegative() ? in[1].smax()",
    ),
    ("any size runs all code", FLOW, "side != decided", "false"),
    ("a join keeps one origin", FLOW, "both.extend(other.get(name));", ""),
    ("a join keeps all branches", FLOW, "other.taken.contains(branch)", "true"),
    ("a branch has its other side", FLOW, "Some(when)), (Target", "Some(!when)), (Target"),
    ("what never runs is code", WHOLE, "|| !never.contains(pc)", "|| true"),
    ("an argument is the one before", WHOLE, "of(edge, local.into())", "of(edge, 0)"),
    ("locals have no defaults", WHOLE, "Origin::Constant(*default)", "Origin::Constant(0)"),
    ("a global has only its first value", WHOLE, "all.push(Edge { routine, values });", ""),
    ("any table holds words", WORDS, "!from.is_disjoint(&self.tables)", "true"),
    ("the word is the last argument", WORDS, "a.unwrap_or(word.address as u16)", "a.unwrap_or(0)"),
    ("any number is a direction", EXITS, "n <= most", "true"),
    ("words are bytes from the index", EXITS, "checked_mul(2)", "checked_mul(1)"),
    ("tests hold the other way", EXITS, "insert((test, side))", "insert((test, !side))"),
    ("nothing is unclear", EXITS, "=> unclear.push(pc)", "=> {}"),
    ("one of two ways is taken", EXITS, "other.datum != deed.datum", "false"),
    ("any number is an object", EXITS, "(1..=objects).contains(&usize::from(*n))", "*n < 999"),
    ("a routine leads to an object", EXITS, "|_| Kind::Routine", "|_| Kind::To"),
    ("a condition is that of any way", EXITS, ".filter(common)", ""),
    ("a copied table loses its places", WHOLE, "match put.copies.and_then", "match None.and_then"),
    ("any write is to any word", WHOLE, "follow == Cells::All && Some(base)", "Some(base)"),
    ("a known branch goes both ways", LINES, "holds.is_some() && side != holds", "false"),
    ("a routine has no lines", LINES, "value.from == From::Table", "false"),
    (
        "arithmetic forgets what was read",
        LINES,
        "(from, From::Else) | (From::Else, from) => from",
        "(From::Table, From::Else) | (From::Else, From::Table) => From::Table",
    ),
    ("a number is compared with itself", LINES, "(first, n + 1)", "(first, 0)"),
    ("the index is the number", GRAMMAR, "index.steps.push((insn.op, constant, first));", ""),
    (
        "the constant comes last",
        GRAMMAR,
        "arithmetic(op, constant, n)",
        "arithmetic(op, n, constant)",
    ),
    ("what is kept is not known", GRAMMAR, "!is_load(insn)", "false"),
    ("no routine is called", GRAMMAR, "if roles.actions.is_empty() {", "if false {"),
    ("all is in the first line", GRAMMAR, "(..=test.at).next_back()", "(..=test.at).next()"),
    ("places start at 0", GRAMMAR, "|n| n + 1)", "|n| n)"),
    ("nothing counts", GRAMMAR, "| Op::DecChk => true", "| Op::DecChk => false"),
    ("no object is looked for", GRAMMAR, "last.unwrap_or(0) as u16", "0"),
    ("any attribute is wanted", GRAMMAR, "whole.can_test(pc, read.value)", "true"),
    (
        "an attribute is for the other object",
        GRAMMAR,
        "looks.insert(*call, place);",
        "looks.insert(*call, 3 - place);",
    ),
    ("any word is a routine", GRAMMAR, "whole.is_routine(address)", "true"),
    (
        "a stack of the story has nothing",
        WHOLE,
        "push.at.iter().any(",
        "push.at.iter().all(|_| false) && push.at.iter().any(",
    ),
    (
        "no line is found for a second time",
        GRAMMAR,
        "lines.retain(|line| !known(line));",
        "lines.clear();",
    ),
    ("the data of a word are the first address", GRAMMAR, "number.wrapping_add(offset)", "number"),
    ("all bytes were read", GRAMMAR, "if !unread.is_empty() {", "if false {"),
    ("a place without a preposition is no object", GRAMMAR, "last.map_or(0, |n| n as u16)", "0"),
    ("an address is another use", GRAMMAR, "site.next.contains(&read.pc)", "false"),
    (
        "the reader can get another number",
        EXITS,
        "same != BTreeSet::from([true])",
        "same.is_empty()",
    ),
    ("one key is enough", TYPED, "chain(b'a'..=b'z')", "chain(b'a'..=b'a')"),
    ("a word stands for itself only", TYPED, "self.stands.insert(value.into());", ""),
    ("bytes between instructions are dropped", ZAP, "w[0].insn.next == w[1].insn.pc", "true"),
    ("any encoding is the same", ZAP, "is_same &= new.next - at == size &&", "is_same |="),
    ("a branch goes the other way", ZAP, "if branch.when { '/' }", "if !branch.when { '/' }"),
    ("a print has no label", ZAP, "routines.contains(&to) || is_text", "routines.contains(&to)"),
    (
        "any number is an address",
        SHOWN,
        "found.push((at, aim(kind, word)?));",
        "found.extend(aim(kind, word).map(|to| (at, to)));",
    ),
    ("bytes are not read by themselves", SHOWN, "if shared ||", "if"),
    (
        "defaults of properties are the next ones",
        SHOWN,
        "u32::from(number).checked_sub(1)?",
        "u32::from(number)",
    ),
    ("nothing is stored", SHOWN, "work.extend(stores.flatten().cloned());", ""),
    ("nothing is put in properties", SHOWN, "work.extend(puts);", "drop(puts);"),
]


def noticed(path: Path) -> str:
    """The tests that fail, or that there is nothing to run."""
    plugin = path.parts[0] == "mlir"
    if plugin:
        build = ["mlir/build.sh", str(Path(os.environ["Z_PLUGIN"]).parent)]
        if subprocess.run(build, capture_output=True, check=False).returncode:
            return "the compiler"
    others = {DESCENT: LISTING_TESTS, AUDIT: LISTING_TESTS, READER: READER_TESTS}
    others |= dict.fromkeys([FLOW, WHOLE, WORDS, EXITS, LINES, GRAMMAR, TYPED], IDIOM_TESTS)
    others |= {ZAP: ZAP_TESTS, SHOWN: PLUGIN_TESTS}
    tests = PLUGIN_TESTS if plugin else others.get(path, TESTS)
    pipes = {"stdout": subprocess.PIPE, "stderr": subprocess.DEVNULL, "text": True}
    with subprocess.Popen(tests, start_new_session=True, **pipes) as run:
        try:
            output, ends = run.communicate(timeout=SECONDS)[0], []
        except subprocess.TimeoutExpired:
            # What the tests have started ends with them.
            os.killpg(run.pid, signal.SIGKILL)
            output, ends = run.communicate()[0], ["the time"]
    lines = (line.split() for line in output.splitlines() if line.startswith("test "))
    failed = [name for _, name, *rest in lines if rest == ["...", "FAILED"]] + ends
    return ", ".join(failed) or ("nothing" if run.returncode == 0 else "the compiler")


def main() -> int:
    """Try the changes that are asked for."""
    missed = 0
    wanted = [c for c in CHANGES if not sys.argv[1:] or {c[0], str(c[1])} & set(sys.argv[1:])]
    for number, (name, path, old, new) in enumerate(wanted, 1):
        text = path.read_text(encoding="utf-8")
        found = "not there"
        if text.count(old) == 1:
            try:
                path.write_text(text.replace(old, new), encoding="utf-8")
                found = noticed(path)
            finally:
                path.write_text(text, encoding="utf-8")
        missed += found in ("not there", "nothing", "the compiler")
        print(f"{number}/{len(wanted)} {name}: {found}", flush=True)
    return min(missed, 1)


if __name__ == "__main__":
    sys.exit(main())
