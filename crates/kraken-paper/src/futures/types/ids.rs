use crate::string_id;
use serde::{Deserialize, Serialize};
use std::fmt;

string_id!(
    /// The caller's own id for an order, echoed back on its fills.
    ClientOrderId
);
