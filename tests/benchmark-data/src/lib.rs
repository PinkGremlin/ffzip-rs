//! Small deterministic workload used by the archive benchmark fixture.

use std::collections::HashMap;
use std::fmt::{self, Display};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
	pub key: String,
	pub region: String,
	pub amount: u64,
	pub tags: Vec<String>,
}

impl Display for Record {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"{}|{}|{}|{}",
			self.key,
			self.region,
			self.amount,
			self.tags.join(",")
		)
	}
}

pub fn summarize(records: &[Record]) -> HashMap<String, u64> {
	let mut totals = HashMap::new();
	for record in records {
		*totals.entry(record.region.clone()).or_insert(0) += record.amount;
		for tag in &record.tags {
			*totals.entry(format!("tag:{tag}")).or_insert(0) += 1;
		}
	}
	totals
}

pub fn filter_region<'a>(records: &'a [Record], region: &str) -> Vec<&'a Record> {
	records
		.iter()
		.filter(|record| record.region.eq_ignore_ascii_case(region))
		.collect()
}

pub fn parse_record(line: &str) -> Result<Record, String> {
	let mut fields = line.split('|');
	let key = fields.next().ok_or("missing key")?.to_string();
	let region = fields.next().ok_or("missing region")?.to_string();
	let amount = fields
		.next()
		.ok_or("missing amount")?
		.parse::<u64>()
		.map_err(|e| format!("invalid amount: {e}"))?;
	let tags = fields
		.next()
		.ok_or("missing tags")?
		.split(',')
		.filter(|tag| !tag.is_empty())
		.map(str::to_string)
		.collect();
	if fields.next().is_some() {
		return Err("too many fields".to_string());
	}
	Ok(Record {
		key,
		region,
		amount,
		tags,
	})
}
