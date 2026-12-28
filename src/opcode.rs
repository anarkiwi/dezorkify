//! The table of opcodes (S 14).

/// Properties of an encoding.
pub(crate) mod flag {
    /// A store variable follows.
    pub const S: u16 = 1;
    /// A branch follows.
    pub const B: u16 = 1 << 1;
    /// Inline text follows.
    pub const T: u16 = 1 << 2;
    /// Two bytes of operand types.
    pub const D: u16 = 1 << 3;
    /// The next instruction is not executed.
    pub const E: u16 = 1 << 4;
    /// The operand is an offset to jump by.
    pub const J: u16 = 1 << 5;
    /// The operand is a routine to call.
    pub const R0: u16 = 1 << 6;
    /// The third operand is a routine for the interpreter to call.
    pub const R2: u16 = 1 << 7;
    /// The fourth operand is a routine for the interpreter to call.
    pub const R3: u16 = 1 << 8;
    /// The first operand is the number of a variable that is read.
    pub const G: u16 = 1 << 9;
    /// The first operand is the number of a variable that is written.
    pub const P: u16 = 1 << 10;
    /// The operand is the byte address of a string.
    pub const A: u16 = 1 << 11;
    /// The operand is the packed address of a string.
    pub const Z: u16 = 1 << 12;
}

/// The first slot of each operand count in a version's row of `FORMS`.
pub(crate) const TWO: usize = 0;
pub(crate) const VAR: usize = 32;
pub(crate) const ONE: usize = 64;
pub(crate) const ZERO: usize = 80;
pub(crate) const EXT: usize = 96;
const SLOTS: usize = 128;

/// What an opcode means in one version.
#[derive(Clone, Copy)]
pub(crate) struct Form {
    pub op: Op,
    pub flags: u16,
}

/// The meaning of an opcode in a supported version.
#[inline]
pub(crate) fn form(version: u8, slot: usize) -> Option<Form> {
    *FORMS.get(usize::from(version).wrapping_sub(3))?.get(slot)?
}

/// Each line has an operation, its name and its encodings: the operand count and number, the
/// first and last version, and the flags.
macro_rules! opcodes {
    ($($op:ident $name:literal
        $([$kind:ident $number:literal, $first:literal to $last:literal $(, $($flag:ident)+)?])+;)*) => {
        /// An operation.
        #[repr(u8)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Op { $($op,)* }

        impl Op {
            /// The name that Inform gives the operation.
            pub fn name(self) -> &'static str {
                match self { $(Op::$op => $name,)* }
            }
        }

        /// The operations as numbers, for constant parameters.
        #[allow(non_upper_case_globals)]
        pub(crate) mod number {
            $(pub const $op: u8 = super::Op::$op as u8;)*
            pub const COUNT: usize = [$($op),*].len();
        }

        static FORMS: [[Option<Form>; SLOTS]; 6] = {
            let mut forms = [[None; SLOTS]; 6];
            $($(
                let mut version = $first;
                while version <= $last {
                    let form = &mut forms[version - 3][$kind + $number];
                    assert!(form.is_none(), "one opcode has two meanings");
                    *form = Some(Form { op: Op::$op, flags: 0 $($(| flag::$flag)+)? });
                    version += 1;
                }
            )+)*
            forms
        };
    };
}

opcodes! {
    Je "je" [TWO 1, 3 to 8, B];
    Jl "jl" [TWO 2, 3 to 8, B];
    Jg "jg" [TWO 3, 3 to 8, B];
    DecChk "dec_chk" [TWO 4, 3 to 8, B G P];
    IncChk "inc_chk" [TWO 5, 3 to 8, B G P];
    Jin "jin" [TWO 6, 3 to 8, B];
    Test "test" [TWO 7, 3 to 8, B];
    Or "or" [TWO 8, 3 to 8, S];
    And "and" [TWO 9, 3 to 8, S];
    TestAttr "test_attr" [TWO 10, 3 to 8, B];
    SetAttr "set_attr" [TWO 11, 3 to 8];
    ClearAttr "clear_attr" [TWO 12, 3 to 8];
    Store "store" [TWO 13, 3 to 8, P];
    InsertObj "insert_obj" [TWO 14, 3 to 8];
    Loadw "loadw" [TWO 15, 3 to 8, S];
    Loadb "loadb" [TWO 16, 3 to 8, S];
    GetProp "get_prop" [TWO 17, 3 to 8, S];
    GetPropAddr "get_prop_addr" [TWO 18, 3 to 8, S];
    GetNextProp "get_next_prop" [TWO 19, 3 to 8, S];
    Add "add" [TWO 20, 3 to 8, S];
    Sub "sub" [TWO 21, 3 to 8, S];
    Mul "mul" [TWO 22, 3 to 8, S];
    Div "div" [TWO 23, 3 to 8, S];
    Mod "mod" [TWO 24, 3 to 8, S];
    Call2s "call_2s" [TWO 25, 4 to 8, S R0];
    Call2n "call_2n" [TWO 26, 5 to 8, R0];
    SetColour "set_colour" [TWO 27, 5 to 8];
    Throw "throw" [TWO 28, 5 to 8, E];
    Jz "jz" [ONE 0, 3 to 8, B];
    GetSibling "get_sibling" [ONE 1, 3 to 8, S B];
    GetChild "get_child" [ONE 2, 3 to 8, S B];
    GetParent "get_parent" [ONE 3, 3 to 8, S];
    GetPropLen "get_prop_len" [ONE 4, 3 to 8, S];
    Inc "inc" [ONE 5, 3 to 8, G P];
    Dec "dec" [ONE 6, 3 to 8, G P];
    PrintAddr "print_addr" [ONE 7, 3 to 8, A];
    Call1s "call_1s" [ONE 8, 4 to 8, S R0];
    RemoveObj "remove_obj" [ONE 9, 3 to 8];
    PrintObj "print_obj" [ONE 10, 3 to 8];
    Ret "ret" [ONE 11, 3 to 8, E];
    Jump "jump" [ONE 12, 3 to 8, E J];
    PrintPaddr "print_paddr" [ONE 13, 3 to 8, Z];
    Load "load" [ONE 14, 3 to 8, S G];
    Not "not" [ONE 15, 3 to 4, S] [VAR 24, 5 to 8, S];
    Call1n "call_1n" [ONE 15, 5 to 8, R0];
    Rtrue "rtrue" [ZERO 0, 3 to 8, E];
    Rfalse "rfalse" [ZERO 1, 3 to 8, E];
    Print "print" [ZERO 2, 3 to 8, T];
    PrintRet "print_ret" [ZERO 3, 3 to 8, T E];
    Nop "nop" [ZERO 4, 3 to 8];
    Save "save" [ZERO 5, 3 to 3, B] [ZERO 5, 4 to 4, S] [EXT 0, 5 to 8, S];
    Restore "restore" [ZERO 6, 3 to 3, B] [ZERO 6, 4 to 4, S] [EXT 1, 5 to 8, S];
    Restart "restart" [ZERO 7, 3 to 8, E];
    RetPopped "ret_popped" [ZERO 8, 3 to 8, E];
    // Infocom's V4 CLEAN-STACK? also uses operandless EXT:21.
    Pop "pop" [ZERO 9, 3 to 4] [EXT 21, 4 to 4];
    Catch "catch" [ZERO 9, 5 to 8, S];
    Quit "quit" [ZERO 10, 3 to 8, E];
    NewLine "new_line" [ZERO 11, 3 to 8];
    ShowStatus "show_status" [ZERO 12, 3 to 3];
    Verify "verify" [ZERO 13, 3 to 8, B];
    Piracy "piracy" [ZERO 15, 5 to 8, B];
    Call "call" [VAR 0, 3 to 3, S R0];
    CallVs "call_vs" [VAR 0, 4 to 8, S R0];
    Storew "storew" [VAR 1, 3 to 8];
    Storeb "storeb" [VAR 2, 3 to 8];
    PutProp "put_prop" [VAR 3, 3 to 8];
    Sread "sread" [VAR 4, 3 to 3] [VAR 4, 4 to 4, R3];
    Aread "aread" [VAR 4, 5 to 8, S R3];
    PrintChar "print_char" [VAR 5, 3 to 8];
    PrintNum "print_num" [VAR 6, 3 to 8];
    Random "random" [VAR 7, 3 to 8, S];
    Push "push" [VAR 8, 3 to 8];
    Pull "pull" [VAR 9, 3 to 5, P] [VAR 9, 6 to 6, S] [VAR 9, 7 to 8, P];
    SplitWindow "split_window" [VAR 10, 3 to 8];
    SetWindow "set_window" [VAR 11, 3 to 8];
    CallVs2 "call_vs2" [VAR 12, 4 to 8, S D R0];
    EraseWindow "erase_window" [VAR 13, 4 to 8];
    EraseLine "erase_line" [VAR 14, 4 to 8];
    SetCursor "set_cursor" [VAR 15, 4 to 8];
    GetCursor "get_cursor" [VAR 16, 4 to 8];
    SetTextStyle "set_text_style" [VAR 17, 4 to 8];
    BufferMode "buffer_mode" [VAR 18, 4 to 8];
    OutputStream "output_stream" [VAR 19, 3 to 8];
    InputStream "input_stream" [VAR 20, 3 to 8];
    SoundEffect "sound_effect" [VAR 21, 3 to 8, R3];
    ReadChar "read_char" [VAR 22, 4 to 8, S R2];
    ScanTable "scan_table" [VAR 23, 4 to 8, S B];
    CallVn "call_vn" [VAR 25, 5 to 8, R0];
    CallVn2 "call_vn2" [VAR 26, 5 to 8, D R0];
    Tokenise "tokenise" [VAR 27, 5 to 8];
    EncodeText "encode_text" [VAR 28, 5 to 8];
    CopyTable "copy_table" [VAR 29, 5 to 8];
    PrintTable "print_table" [VAR 30, 5 to 8];
    CheckArgCount "check_arg_count" [VAR 31, 5 to 8, B];
    LogShift "log_shift" [EXT 2, 5 to 8, S];
    ArtShift "art_shift" [EXT 3, 5 to 8, S];
    SetFont "set_font" [EXT 4, 5 to 8, S];
    DrawPicture "draw_picture" [EXT 5, 6 to 6];
    PictureData "picture_data" [EXT 6, 6 to 6, B];
    ErasePicture "erase_picture" [EXT 7, 6 to 6];
    SetMargins "set_margins" [EXT 8, 6 to 6];
    SaveUndo "save_undo" [EXT 9, 5 to 8, S];
    RestoreUndo "restore_undo" [EXT 10, 5 to 8, S];
    PrintUnicode "print_unicode" [EXT 11, 5 to 8];
    CheckUnicode "check_unicode" [EXT 12, 5 to 8, S];
    SetTrueColour "set_true_colour" [EXT 13, 5 to 8];
    MoveWindow "move_window" [EXT 16, 6 to 6];
    WindowSize "window_size" [EXT 17, 6 to 6];
    WindowStyle "window_style" [EXT 18, 6 to 6];
    GetWindProp "get_wind_prop" [EXT 19, 6 to 6, S];
    ScrollWindow "scroll_window" [EXT 20, 6 to 6];
    PopStack "pop_stack" [EXT 21, 6 to 6];
    ReadMouse "read_mouse" [EXT 22, 6 to 6];
    MouseWindow "mouse_window" [EXT 23, 6 to 6];
    PushStack "push_stack" [EXT 24, 6 to 6, B];
    PutWindProp "put_wind_prop" [EXT 25, 6 to 6];
    PrintForm "print_form" [EXT 26, 6 to 6];
    MakeMenu "make_menu" [EXT 27, 6 to 6, B];
    PictureTable "picture_table" [EXT 28, 6 to 6];
    BufferScreen "buffer_screen" [EXT 29, 6 to 6, S];
}
