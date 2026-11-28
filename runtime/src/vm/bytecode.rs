//! Conjunto de opcodes de bytecode UnrealScript (`EX_*`) e estruturas de codigo compilado.

/// Codigos de token de expressao padrao do Unreal Engine 2 (`EExprToken`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExToken {
    LocalVariable = 0x00,
    InstanceVariable = 0x01,
    DefaultVariable = 0x02,
    Return = 0x04,
    Switch = 0x05,
    Jump = 0x06,
    JumpIfNot = 0x07,
    Stop = 0x08,
    Assert = 0x09,
    Case = 0x0A,
    Nothing = 0x0B,
    LabelTable = 0x0C,
    GotoLabel = 0x0D,
    Let = 0x0F,
    DynArrayElement = 0x10,
    New = 0x11,
    ClassContext = 0x12,
    MetaCast = 0x13,
    SelfToken = 0x17,
    Skip = 0x18,
    Context = 0x19,
    ArrayElement = 0x1A,
    VirtualFunction = 0x1B,
    FinalFunction = 0x1C,
    IntConst = 0x1D,
    FloatConst = 0x1E,
    StringConst = 0x1F,
    ObjectConst = 0x20,
    NameConst = 0x21,
    RotationConst = 0x22,
    VectorConst = 0x23,
    ByteConst = 0x24,
    TrueToken = 0x27,
    FalseToken = 0x28,
    NoObject = 0x2A,
    DynamicCast = 0x2E,
    Iterator = 0x2F,
    IteratorPop = 0x30,
    IteratorNext = 0x31,
    StructMember = 0x36,
    DynArrayLength = 0x37,
    GlobalFunction = 0x38,
    PrimitiveCast = 0x39,
    DynArrayInsert = 0x40,
    DynArrayRemove = 0x41,
    DelegateFunction = 0x42,
    LetDelegate = 0x44,
}

/// Especificacao de argumento em chamada de funcao/operador.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgSpec {
    /// Argumento omitido (ex.: `spawn(Cls, , , Loc, Rot)`).
    Omitted,
    /// Expressao por valor (empilhada na pilha de valores).
    Value,
    /// Expressao enderecavel empilhada tanto na pilha de valores quanto na pilha de LValues (para `out`).
    LValue,
}

/// Operadores unarios da VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
    Neg,
    BitNot,
}

/// Operadores binarios da VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Shl,
    Shr,
    UShr,
    BitAnd,
    BitXor,
    BitOr,
    LogicalXor,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    ApproxEq,
    Concat,
    SpaceConcat,
    Dot,
    Cross,
    ClockwiseFrom,
}

/// Operadores de atribuicao composta (`+=`, `-=`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ConcatAssign,
    SpaceConcatAssign,
}

/// Instrucao compilada da VM de bytecode UnrealScript.
#[derive(Debug, Clone)]
pub enum Op {
    Nop,
    Pop,
    Dup,

    // Constantes
    PushNone,
    PushBool(bool),
    PushByte(u8),
    PushInt(i32),
    PushFloat(f32),
    PushString(String),
    PushName(String),
    PushClass(String),
    PushAssetRef { class_name: String, path: String },
    PushSelf,
    MakeVector,
    MakeRotator,
    ArrayCount(String),

    // Leitura de variaveis/membros/indices
    LoadVar(String),
    LoadDefault { class_from_stack: bool, prop: String },
    GetMember(String),
    GetIndex,

    // Construcao de LValue na pilha de LValues (e opcionalmente seu valor)
    LValVar { name: String, push_val: bool },
    LValDefault { class_from_stack: bool, prop: String, push_val: bool },
    LValFromValue,
    LValField { field: String, push_val: bool },
    LValIndex { push_val: bool },

    // Escrita via LValue no topo da pilha de LValues
    Assign(AssignOp),
    IncDec { is_inc: bool, is_post: bool },

    // Operacoes dinamicas de `array<T>` sobre o LValue no topo
    DynArrayInsert,
    DynArrayRemove,

    // Expressoes e conversoes
    Unary(UnaryOp),
    Binary(BinaryOp),
    Cast { target_type: String, meta_class: Option<String> },
    NewObject { has_outer: bool, has_name: bool, has_flags: bool },

    // Controle de fluxo
    Jump(usize),
    JumpIfFalse(usize),
    /// Curto-circuito `&&`: se topo for `false`, mantem `false` e salta; senao desempilha e avalia RHS.
    JumpIfFalseKeep(usize),
    /// Curto-circuito `||`: se topo for `true`, mantem `true` e salta; senao desempilha e avalia RHS.
    JumpIfTrueKeep(usize),
    /// Compara valor do `switch` (mantido no topo se nao bater; desempilha e salta para corpo se bater).
    SwitchCase(usize),
    GotoLabelExpr,
    Return { has_value: bool },
    Stop,
    Assert { line: usize },

    // Chamadas
    Call {
        name: String,
        args: Vec<ArgSpec>,
    },
    CallSuper {
        super_class: Option<String>,
        name: String,
        args: Vec<ArgSpec>,
    },
    CallGlobal {
        name: String,
        args: Vec<ArgSpec>,
    },
    CallContext {
        name: String,
        args: Vec<ArgSpec>,
    },
    CallStatic {
        explicit_class: Option<String>,
        name: String,
        args: Vec<ArgSpec>,
    },

    // Iteradores (`foreach`)
    BeginIterator {
        has_context: bool,
        name: String,
        args: Vec<ArgSpec>,
        end_pc: usize,
    },
    NextIterator {
        loop_pc: usize,
        end_pc: usize,
    },
    PopIterator,
}

impl Op {
    /// Mapeamento para o codigo `EX_*` correspondente do formato de bytecode UE2.
    pub fn ex_token(&self) -> ExToken {
        match self {
            Self::Nop | Self::Pop | Self::Dup => ExToken::Nothing,
            Self::PushNone => ExToken::NoObject,
            Self::PushBool(true) => ExToken::TrueToken,
            Self::PushBool(false) => ExToken::FalseToken,
            Self::PushByte(_) => ExToken::ByteConst,
            Self::PushInt(_) | Self::ArrayCount(_) => ExToken::IntConst,
            Self::PushFloat(_) => ExToken::FloatConst,
            Self::PushString(_) => ExToken::StringConst,
            Self::PushName(_) => ExToken::NameConst,
            Self::PushClass(_) | Self::PushAssetRef { .. } => ExToken::ObjectConst,
            Self::PushSelf => ExToken::SelfToken,
            Self::MakeVector => ExToken::VectorConst,
            Self::MakeRotator => ExToken::RotationConst,
            Self::LoadVar(_) | Self::LValVar { .. } => ExToken::InstanceVariable,
            Self::LoadDefault { .. } | Self::LValDefault { .. } => ExToken::DefaultVariable,
            Self::LValFromValue => ExToken::Context,
            Self::GetMember(_) | Self::LValField { .. } => ExToken::StructMember,
            Self::GetIndex | Self::LValIndex { .. } => ExToken::DynArrayElement,
            Self::Assign(_) => ExToken::Let,
            Self::IncDec { .. } | Self::Unary(_) | Self::Binary(_) => ExToken::FinalFunction,
            Self::DynArrayInsert => ExToken::DynArrayInsert,
            Self::DynArrayRemove => ExToken::DynArrayRemove,
            Self::Cast { meta_class: Some(_), .. } => ExToken::MetaCast,
            Self::Cast { .. } => ExToken::DynamicCast,
            Self::NewObject { .. } => ExToken::New,
            Self::Jump(_) => ExToken::Jump,
            Self::JumpIfFalse(_) | Self::JumpIfFalseKeep(_) | Self::JumpIfTrueKeep(_) => {
                ExToken::JumpIfNot
            }
            Self::SwitchCase(_) => ExToken::Case,
            Self::GotoLabelExpr => ExToken::GotoLabel,
            Self::Return { .. } => ExToken::Return,
            Self::Stop => ExToken::Stop,
            Self::Assert { .. } => ExToken::Assert,
            Self::Call { .. } | Self::CallContext { .. } => ExToken::VirtualFunction,
            Self::CallSuper { .. } | Self::CallStatic { .. } => ExToken::FinalFunction,
            Self::CallGlobal { .. } => ExToken::GlobalFunction,
            Self::BeginIterator { .. } => ExToken::Iterator,
            Self::NextIterator { .. } => ExToken::IteratorNext,
            Self::PopIterator => ExToken::IteratorPop,
        }
    }
}

/// Bloco de bytecode compilado com tabela de rotulos (`Begin:`, etc.).
#[derive(Debug, Clone, Default)]
pub struct BytecodeChunk {
    pub ops: Vec<Op>,
    pub labels: std::collections::BTreeMap<String, usize>,
}
