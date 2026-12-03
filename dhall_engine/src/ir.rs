use core::convert::{From, TryInto};
use dhall::semantics::{Nir, NirKind};
use dhall::syntax::{NaiveDouble, NumKind};

#[derive(Debug)]
pub struct DhallIRError;
pub struct DhallIR<'ctx>(Nir<'ctx>);

impl<'ctx> From<bool> for DhallIR<'ctx> {
    fn from(flag: bool) -> Self {
        Self(Nir::from_kind(NirKind::Num(NumKind::Bool(flag))))
    }
}

impl<'ctx> TryInto<bool> for DhallIR<'ctx> {
    type Error = DhallIRError;

    fn try_into(self: DhallIR<'ctx>) -> Result<bool, DhallIRError> {
        match self.0.kind() {
            NirKind::Num(NumKind::Bool(flag)) => Ok(*flag),
            _ => Err(DhallIRError),
        }
    }
}

impl<'ctx> From<&'ctx str> for DhallIR<'ctx> {
    fn from(string_slice: &'ctx str) -> Self {
        Self(Nir::from_text(string_slice))
    }
}

impl<'ctx> TryInto<String> for DhallIR<'ctx> {
    type Error = DhallIRError;

    fn try_into(self: DhallIR<'ctx>) -> Result<String, DhallIRError> {
        match self.0.kind() {
            NirKind::TextLit(txt) => {
                txt.as_text().map_or(Err(DhallIRError), |value| Ok(value))
            }
            _ => Err(DhallIRError),
        }
    }
}

impl<'ctx> From<u64> for DhallIR<'ctx> {
    fn from(number: u64) -> Self {
        Self(Nir::from_kind(NirKind::Num(NumKind::Natural(number))))
    }
}

impl<'ctx> TryInto<u64> for DhallIR<'ctx> {
    type Error = DhallIRError;

    fn try_into(self: DhallIR<'ctx>) -> Result<u64, DhallIRError> {
        match self.0.kind() {
            NirKind::Num(NumKind::Natural(number)) => Ok(*number),
            _ => Err(DhallIRError),
        }
    }
}

impl<'ctx> From<i64> for DhallIR<'ctx> {
    fn from(number: i64) -> Self {
        Self(Nir::from_kind(NirKind::Num(NumKind::Integer(number))))
    }
}

impl<'ctx> TryInto<i64> for DhallIR<'ctx> {
    type Error = DhallIRError;

    fn try_into(self: DhallIR<'ctx>) -> Result<i64, DhallIRError> {
        match self.0.kind() {
            NirKind::Num(NumKind::Integer(number)) => Ok(*number),
            _ => Err(DhallIRError),
        }
    }
}

impl<'ctx> From<f64> for DhallIR<'ctx> {
    fn from(number: f64) -> Self {
        Self(Nir::from_kind(NirKind::Num(NumKind::Double(
            NaiveDouble::from(number),
        ))))
    }
}

impl<'ctx> TryInto<f64> for DhallIR<'ctx> {
    type Error = DhallIRError;

    fn try_into(self: DhallIR<'ctx>) -> Result<f64, DhallIRError> {
        match self.0.kind() {
            NirKind::Num(NumKind::Double(number)) => Ok((*number).into()),
            _ => Err(DhallIRError),
        }
    }
}
