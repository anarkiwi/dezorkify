//===- Z.td - The dialect of the Z-machine --------------------------------===//
//
// The operations of docs/pcode.md that no standard dialect has. S cites the
// Z-Machine Standards Document 1.1.
//
//===----------------------------------------------------------------------===//

include "mlir/IR/AttrTypeBase.td"
include "mlir/IR/EnumAttr.td"
include "mlir/IR/OpBase.td"
include "mlir/IR/SymbolInterfaces.td"
include "mlir/Interfaces/InferIntRangeInterface.td"
include "mlir/Interfaces/SideEffectInterfaces.td"

def ZDialect : Dialect {
  let name = "z";
  let cppNamespace = "::z";
  let hasOperationAttrVerify = 1;
  let useDefaultAttributePrinterParser = 1;
  let hasConstantMaterializer = 1;
  let dependentDialects = ["::mlir::arith::ArithDialect"];
}

//===----------------------------------------------------------------------===//
// Facts
//===----------------------------------------------------------------------===//

def Numbers : AttrDef<ZDialect, "Numbers"> {
  let summary = "The numbers that a value can be, in order";
  let mnemonic = "numbers";
  let parameters = (ins ArrayRefParameter<"int32_t">:$numbers);
  let assemblyFormat = "`<` $numbers `>`";
}
def Range : AttrDef<ZDialect, "Range"> {
  let summary = "A value is a multiple of the stride from the least one";
  let mnemonic = "range";
  let parameters = (ins "int32_t":$low, "int32_t":$high, "int32_t":$stride);
  let assemblyFormat = "`<` $low `to` $high `by` $stride `>`";
}
def EndKind
    : I32EnumAttr<"EndKind", "why a table ends",
                  [I32EnumAttrCase<"Length", 0, "length">,
                   I32EnumAttrCase<"Format", 1, "format">,
                   I32EnumAttrCase<"Next", 2, "next">,
                   I32EnumAttrCase<"Family", 3, "family">]> {
  let cppNamespace = "::z";
}
def End : AttrDef<ZDialect, "End"> {
  let summary = "Where a table is, and the least and the most of its end";
  let mnemonic = "end";
  let parameters = (ins EnumParameter<EndKind>:$why, "int32_t":$start,
                        "int32_t":$end, "int32_t":$least, "int32_t":$most);
  let assemblyFormat =
      "`<` $why $start `to` $end `,` $least `to` $most `>`";
}

//===----------------------------------------------------------------------===//
// Effects
//===----------------------------------------------------------------------===//

/// Bytes that belong to none of the next four.
def Memory : Resource<"::z::Memory">;
def Globals : Resource<"::z::Globals">;
def Attributes : Resource<"::z::Attributes">;
def Links : Resource<"::z::Links">;
def Properties : Resource<"::z::Properties">;
/// Locals and stack of a routine that keeps them, and how it was called.
def Frame : Resource<"::z::Frame">;
def Random : Resource<"::z::Random">;
def Input : Resource<"::z::Input">;
def Output : Resource<"::z::Output">;

/// An address can lead to the bytes of any of them.
defvar ReadAll = [MemRead<Memory>, MemRead<Globals>, MemRead<Attributes>,
                  MemRead<Links>, MemRead<Properties>];
defvar WriteAll = [MemWrite<Memory>, MemWrite<Globals>, MemWrite<Attributes>,
                   MemWrite<Links>, MemWrite<Properties>];

class Read<Resource of> : MemoryEffects<[MemRead<of>]>;
class Write<Resource of> : MemoryEffects<[MemWrite<of>]>;
class Change<Resource of> : MemoryEffects<[MemRead<of>, MemWrite<of>]>;

def Ranged : DeclareOpInterfaceMethods<InferIntRangeInterface,
                                       ["inferResultRanges"]>;

//===----------------------------------------------------------------------===//
// Arithmetic
//===----------------------------------------------------------------------===//

class ZOp<string name, list<Trait> traits = []> : Op<ZDialect, name, traits>;

class Binary<string name, string text, list<Trait> traits = []>
    : ZOp<name, [Pure, Ranged] # traits> {
  let summary = text;
  let hasFolder = 1;
  let arguments = (ins I16:$lhs, I16:$rhs);
  let results = (outs I16:$value);
  let assemblyFormat = "$lhs `,` $rhs attr-dict";
}
def Div : Binary<"div", "Signed quotient towards 0. -32768 / -1 is -32768">;
def Rem : Binary<"rem", "Signed remainder with the sign of the dividend">;
def Lsh : Binary<"lsh", "Shift left, or right with zeros if the places are "
                        "negative. 0 from 16 places">;
def Ash : Binary<"ash", "Shift left, or right with the sign if the places are "
                        "negative. 0 from 16 places to the left, 0 or -1 to "
                        "the right">;

//===----------------------------------------------------------------------===//
// Memory. Addresses are modulo 65536
//===----------------------------------------------------------------------===//

class Load<string name, string text, list<Trait> traits = []>
    : ZOp<name, [MemoryEffects<ReadAll>] # traits> {
  let summary = text;
  let arguments = (ins I16:$base, I16:$index);
  let results = (outs I16:$value);
  let assemblyFormat = "$base `[` $index `]` attr-dict";
}
def Loadb : Load<"loadb", "The byte at base + index", [Ranged]>;
def Loadw : Load<"loadw", "The word at base + 2 * index">;

class Store<string name, string text>
    : ZOp<name, [MemoryEffects<WriteAll>]> {
  let summary = text;
  let arguments = (ins I16:$value, I16:$base, I16:$index);
  let assemblyFormat = "$value `,` $base `[` $index `]` attr-dict";
}
def Storeb : Store<"storeb", "Write the low byte to base + index">;
def Storew : Store<"storew", "Write the word to base + 2 * index">;

def Scan : ZOp<"scan", [MemoryEffects<ReadAll>]> {
  let summary = "The address of the first field that has the value, or 0";
  let description = [{
    Bit 7 of the form says that fields are words and not bytes, and the other
    bits how far they are apart (S 15 scan_table).
  }];
  let arguments = (ins I16:$value, I16:$table, I16:$count, I16:$form);
  let results = (outs I16:$address);
  let assemblyFormat = "$value `,` $table `,` $count `,` $form attr-dict";
}

def Copy : ZOp<"copy", [MemoryEffects<ReadAll # WriteAll>]> {
  let summary = "Copy a table, or fill it with 0 if the target is 0";
  let description = [{
    A positive size keeps the bytes of the source where the two overlap. A
    negative one copies forwards, whatever that does to them (S 15 copy_table).
  }];
  let arguments = (ins I16:$from, I16:$to, I16:$size);
  let assemblyFormat = "$from `,` $to `,` $size attr-dict";
}

//===----------------------------------------------------------------------===//
// Variables
//===----------------------------------------------------------------------===//

def GlobalNumber : ConfinedAttr<I16Attr, [IntMinValue<16>, IntMaxValue<255>]>;

def Get : ZOp<"get", [Read<Globals>]> {
  let summary = "A global variable by its number from 16";
  let arguments = (ins GlobalNumber:$variable);
  let results = (outs I16:$value);
  let assemblyFormat = "$variable attr-dict";
}
def Set : ZOp<"set", [Write<Globals>]> {
  let summary = "Write a global variable";
  let arguments = (ins GlobalNumber:$variable, I16:$value);
  let assemblyFormat = "$variable `,` $value attr-dict";
}

def Push : ZOp<"push", [Change<Frame>]> {
  let summary = "Put a value on the stack";
  let arguments = (ins I16:$value);
  let assemblyFormat = "$value attr-dict";
}
def Pop : ZOp<"pop", [Change<Frame>]> {
  let summary = "Take a value from the stack";
  let results = (outs I16:$value);
  let assemblyFormat = "attr-dict";
}
def Getvar : ZOp<"getvar", [MemoryEffects<[MemRead<Frame>, MemRead<Globals>]>]> {
  let summary = "The variable that the low byte of a value names";
  let description = "Variable 0 is the top of the stack, which stays (S 6.3.4).";
  let arguments = (ins I16:$variable);
  let results = (outs I16:$value);
  let assemblyFormat = "$variable attr-dict";
}
def Setvar
    : ZOp<"setvar", [MemoryEffects<[MemWrite<Frame>, MemWrite<Globals>]>]> {
  let summary = "Write the variable that the low byte of a value names";
  let description = "Variable 0 replaces the top of the stack (S 6.3.4).";
  let arguments = (ins I16:$variable, I16:$value);
  let assemblyFormat = "$variable `,` $value attr-dict";
}

//===----------------------------------------------------------------------===//
// Objects. Object 0 has no attributes, no properties and the relatives 0, and
// changes to it do nothing
//===----------------------------------------------------------------------===//

def Attr : ZOp<"attr", [Read<Attributes>]> {
  let summary = "Whether an object has an attribute";
  let arguments = (ins I16:$object, I16:$attribute);
  let results = (outs I1:$has);
  let assemblyFormat = "$object `[` $attribute `]` attr-dict";
}
def Setattr : ZOp<"setattr", [Change<Attributes>]> {
  let summary = "Give an attribute to an object or take it";
  let arguments = (ins I16:$object, I16:$attribute, BoolAttr:$has);
  let assemblyFormat = "$object `[` $attribute `]` `,` $has attr-dict";
}

class Relative<string name, string text> : ZOp<name, [Read<Links>, Ranged]> {
  let summary = text;
  let arguments = (ins I16:$object);
  let results = (outs I16:$relative);
  let assemblyFormat = "$object attr-dict";
}
def Parent : Relative<"parent", "The parent of an object, or 0">;
def Sibling : Relative<"sibling", "The next object with the same parent, or 0">;
def Child : Relative<"child", "The first child of an object, or 0">;

def Insert : ZOp<"insert", [Change<Links>]> {
  let summary = "Make an object the first child of another one";
  let arguments = (ins I16:$object, I16:$parent);
  let assemblyFormat = "$object `,` $parent attr-dict";
}
def Remove : ZOp<"remove", [Change<Links>]> {
  let summary = "Take an object from its parent";
  let arguments = (ins I16:$object);
  let assemblyFormat = "$object attr-dict";
}

class PropertyOp<string name, string text, list<Trait> traits = []>
    : ZOp<name, [Read<Properties>] # traits> {
  let summary = text;
  let arguments = (ins I16:$object, I16:$property);
  let results = (outs I16:$value);
  let assemblyFormat = "$object `[` $property `]` attr-dict";
}
def Prop : PropertyOp<"prop", "The byte or the first word of a property, or "
                              "its default">;
def Propaddr : PropertyOp<"propaddr", "The address of the data of a property, "
                                      "or 0">;
def Propnext : PropertyOp<"propnext", "The number of the property after one, "
                                      "or of the first after 0", [Ranged]>;
def Setprop : ZOp<"setprop", [Change<Properties>]> {
  let summary = "Write the byte or the first word of a property";
  let arguments = (ins I16:$object, I16:$property, I16:$value);
  let assemblyFormat = "$object `[` $property `]` `,` $value attr-dict";
}
def Proplen : ZOp<"proplen", [MemoryEffects<ReadAll>, Ranged]> {
  let summary = "The size of the property with its data at an address, 0 for 0";
  let arguments = (ins I16:$address);
  let results = (outs I16:$size);
  let assemblyFormat = "$address attr-dict";
}

//===----------------------------------------------------------------------===//
// Calls
//===----------------------------------------------------------------------===//

def Dispatch
    : ZOp<"dispatch",
          [DeclareOpInterfaceMethods<SymbolUserOpInterface>,
           MemoryEffects<ReadAll # WriteAll #
                         [MemRead<Random>, MemWrite<Random>, MemRead<Input>,
                          MemWrite<Input>, MemRead<Output>,
                          MemWrite<Output>]>]> {
  let summary = "Call the routine at a packed address. Address 0 gives 0";
  let description = [{
    The targets are the routines that it is known to call, and `complete` says
    that there are no others. Locals without an argument have the initial
    values of the routine, and arguments without a local are dropped.
  }];
  let arguments = (ins I16:$address, Variadic<I16>:$arguments,
                       FlatSymbolRefArrayAttr:$targets, UnitAttr:$complete);
  let results = (outs I16:$value);
  let assemblyFormat = [{
    $address `(` $arguments `)` $targets (`complete` $complete^)? attr-dict
  }];
  let hasVerifier = 1;
}
def Arguments : ZOp<"arguments", [Read<Frame>, Ranged]> {
  let summary = "The number of arguments that the routine was given";
  let results = (outs I16:$count);
  let assemblyFormat = "attr-dict";
}
def Catch : ZOp<"catch", [Read<Frame>]> {
  let summary = "The value that makes `z.throw` return from this routine";
  let results = (outs I16:$frame);
  let assemblyFormat = "attr-dict";
}

//===----------------------------------------------------------------------===//
// Input and chance
//===----------------------------------------------------------------------===//

defvar Waits = [MemRead<Input>, MemWrite<Input>, MemWrite<Output>];

def Line : ZOp<"line", [MemoryEffects<ReadAll # WriteAll # Waits>, Ranged]> {
  let summary = "Wait for a line, and write it and its words to memory";
  let description = [{
    `late` says that so many tenths of a second have passed without the end of
    the line, which never happens if the time is 0. Then nothing is written.
    With `stop` the input ends at once as if nothing was typed, and the key is
    0. The words are left out if their buffer is 0.
  }];
  let arguments = (ins I16:$text, I16:$words, I16:$time, I1:$stop);
  let results = (outs I16:$key, I1:$late);
  let assemblyFormat = "$text `,` $words `,` $time `,` $stop attr-dict";
}
def Key : ZOp<"key", [MemoryEffects<Waits>, Ranged]> {
  let summary = "Wait for a key. The rest is as for `z.line`";
  let arguments = (ins I16:$time, I1:$stop);
  let results = (outs I16:$key, I1:$late);
  let assemblyFormat = "$time `,` $stop attr-dict";
}
def RandomOp : ZOp<"random", [Change<Random>, Ranged]> {
  let summary = "A number from 1 to the range, or 0 and a new seed";
  let arguments = (ins I16:$range);
  let results = (outs I16:$value);
  let assemblyFormat = "$range attr-dict";
}

//===----------------------------------------------------------------------===//
// Outside
//===----------------------------------------------------------------------===//

def PrintKind
    : I32EnumAttr<"PrintKind", "what is printed",
                  [I32EnumAttrCase<"Text", 0, "text">,
                   I32EnumAttrCase<"Line", 1, "line">,
                   I32EnumAttrCase<"Char", 2, "char">,
                   I32EnumAttrCase<"Num", 3, "num">,
                   I32EnumAttrCase<"Unicode", 4, "unicode">,
                   I32EnumAttrCase<"Address", 5, "address">,
                   I32EnumAttrCase<"String", 6, "string">,
                   I32EnumAttrCase<"Object", 7, "object">,
                   I32EnumAttrCase<"Table", 8, "table">,
                   I32EnumAttrCase<"Form", 9, "form">]> {
  let cppNamespace = "::z";
}

def Print
    : ZOp<"print", [MemoryEffects<ReadAll # WriteAll # [MemWrite<Output>]>]> {
  let summary = "Print something";
  let description = [{
    `text` is the text at the address `at`. The others have operands: a ZSCII
    code, a signed number, a Unicode character, the byte address or the packed
    address of a text, an object, `table` with its width, height and skip, and a
    formatted table. Output stream 3 can write what is printed to memory.
  }];
  let arguments = (ins PrintKind:$kind, Variadic<I16>:$values,
                       OptionalAttr<I32Attr>:$at);
  let assemblyFormat = "$kind `(` $values `)` (`at` $at^)? attr-dict";
  let hasVerifier = 1;
}

def Sys : ZOp<"sys", [DeclareOpInterfaceMethods<MemoryEffectsOpInterface>]> {
  let summary = "What the interpreter does for an instruction by its name";
  let description = [{
    `reads` and `writes` say whether it does so to memory. The result of an
    instruction that branches is not 0 if its condition holds.
  }];
  let arguments = (ins StrAttr:$name, Variadic<I16>:$values,
                       UnitAttr:$reads, UnitAttr:$writes);
  let results = (outs Optional<I16>:$value);
  let assemblyFormat = [{
    $name `(` $values `)` (`reads` $reads^)? (`writes` $writes^)? attr-dict
    (`->` type($value)^)?
  }];
}

//===----------------------------------------------------------------------===//
// Ends of a block
//===----------------------------------------------------------------------===//

def Throw : ZOp<"throw", [Terminator]> {
  let summary = "Return a value from the routine that `z.catch` gave";
  let arguments = (ins I16:$value, I16:$frame);
  let assemblyFormat = "$value `,` $frame attr-dict";
}
def Jump : ZOp<"jump", [Terminator]> {
  let summary = "Go on at an address plus a signed value";
  let description = "Where that is in the routine is not known.";
  let arguments = (ins I32Attr:$address, I16:$offset);
  let assemblyFormat = "$address `[` $offset `]` attr-dict";
}

def StopKind
    : I32EnumAttr<"StopKind", "why a run ends",
                  [I32EnumAttrCase<"Quit", 0, "quit">,
                   I32EnumAttrCase<"Restart", 1, "restart">,
                   I32EnumAttrCase<"Fault", 2, "fault">]> {
  let cppNamespace = "::z";
}
def Stop : ZOp<"stop", [Terminator]> {
  let summary = "End the run";
  let description = [{
    `restart` begins it again. `fault` is where a run breaks a rule, as there
    is no instruction.
  }];
  let arguments = (ins StopKind:$kind);
  let assemblyFormat = "$kind attr-dict";
}
