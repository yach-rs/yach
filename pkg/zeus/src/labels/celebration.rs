use hades::user::BillNumber;

pub(crate) const RETURN_TO_SONYA: &str = "Return to Sonya";
pub(crate) const DISMISS: &str = "Close celebration";
pub(crate) const NOW_TURNS_ON: &str = "Now turns on too.";
pub(crate) const YACH: &str = "Yach";
pub(crate) const SONYA: &str = "Sonya · chief of staff";
pub(crate) const SONYA_AVATAR: &str = "S";
pub(crate) const WELCOME: &str = "Welcome to Yach.";
pub(crate) const EARNED: &str = "You earned a Bill.";
pub(crate) const PREPARING: &str = "Preparing Hello World…";
pub(crate) const PREPARATION_FAILED: &str = "Hello World could not be prepared.";
pub(crate) const RETRY: &str = "Retry";

pub(crate) fn unlocked(number: BillNumber) -> &'static str {
    match number {
        BillNumber::Bill01 => "You're ready to begin",
        BillNumber::Bill02s => "Unlocked: Context",
        BillNumber::Bill02r => "Unlocked: Work",
        BillNumber::Bill02c => "Unlocked: Machines",
        BillNumber::Bill02Orientation => "Orientation complete",
        BillNumber::Bill02Approval => "First approval",
        BillNumber::Bill03Stages => "Workshop Phases",
        BillNumber::Bill03Routines => "Workshop Routines",
        BillNumber::Bill03Build => "Workshop Build",
        BillNumber::Bill03Context => "Workshop Context",
        BillNumber::Bill03Terrain => "Workshop Machines",
    }
}

pub(crate) fn open(number: BillNumber) -> &'static str {
    match number {
        BillNumber::Bill01 => "Continue",
        BillNumber::Bill02s => "Open Context",
        BillNumber::Bill02r => "Open Work",
        BillNumber::Bill02c => "Open Machines",
        BillNumber::Bill02Orientation | BillNumber::Bill02Approval => "Continue",
        BillNumber::Bill03Stages => "Open Workshop Phases",
        BillNumber::Bill03Routines => "Open Workshop Routines",
        BillNumber::Bill03Build => "Open Workshop Build",
        BillNumber::Bill03Context => "Open Workshop Context",
        BillNumber::Bill03Terrain => "Open Workshop Machines",
    }
}

pub(crate) fn bill_number(number: BillNumber) -> &'static str {
    match number {
        BillNumber::Bill01 => "Bill 01",
        BillNumber::Bill02s => "Bill 02s",
        BillNumber::Bill02r => "Bill 02r",
        BillNumber::Bill02c => "Bill 02c",
        BillNumber::Bill02Orientation => "Bill 02 · Orientation",
        BillNumber::Bill02Approval => "Bill 02 · Approval",
        BillNumber::Bill03Stages => "Bill 03 · Phases",
        BillNumber::Bill03Routines => "Bill 03 · Routines",
        BillNumber::Bill03Build => "Bill 03 · Build",
        BillNumber::Bill03Context => "Bill 03 · Context",
        BillNumber::Bill03Terrain => "Bill 03 · Machines",
    }
}
