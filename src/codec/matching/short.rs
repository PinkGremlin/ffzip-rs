pub(crate) fn short_period(input: &[u8]) -> Option<usize> {
	const PROBE: usize = 64;
	if input.len() < 16 * 1024 {
		return None;
	}
	// Most chunks fail the short probe, without walking the rest of the input.
	let period = (1..=4).find(|&n| input[n..PROBE] == input[..PROBE - n])?;
	(input[period..] == input[..input.len() - period]).then_some(period)
}
