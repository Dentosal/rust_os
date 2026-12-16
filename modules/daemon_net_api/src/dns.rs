use alloc::string::String;
use alloc::vec::Vec;

use libd7::net::d7net::*;

/// Name and record type, as in `Network::dns_resolve`
pub type Query = (String, dns::QueryType);
pub type Answer = Result<Vec<dns::QueryResult>, dns::NxDomain>;
