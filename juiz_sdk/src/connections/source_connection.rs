use crate::prelude::*;

use super::connection::Connection;

pub trait SourceConnection: Connection {
    fn is_source_updated(&self) -> JuizResult<bool>;

    fn invoke_source(&mut self) -> JuizResult<CapsulePtr>;

    fn pull(&self) -> JuizResult<CapsulePtr>;
}
