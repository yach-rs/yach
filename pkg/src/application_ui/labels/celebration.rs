use crate::user::BillNumber;

pub(crate) const OPEN_UNLOCKED_VIEW: &str = "Open unlocked view";
pub(crate) const RETURN_TO_SONYA: &str = "Return to Sonya";
pub(crate) const DISMISS: &str = "Close celebration";
pub(crate) const NOW_TURNS_ON: &str = "Now turns on too.";

pub(crate) fn bill_number(number: BillNumber) -> &'static str {
    match number {
        BillNumber::Bill01 => "Bill 01",
        BillNumber::Bill02s => "Bill 02s",
        BillNumber::Bill02r => "Bill 02r",
        BillNumber::Bill02c => "Bill 02c",
    }
}
