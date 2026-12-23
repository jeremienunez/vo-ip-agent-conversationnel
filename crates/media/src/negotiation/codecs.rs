use crate::sdp::Codec;

/// The codecs of a phone, completed with G.711. The keys come last.
pub(super) fn with_g711(wanted: &[Codec]) -> Vec<Codec> {
    let is_relayed = |codec: &&Codec| {
        // Redundancy refers to other codecs by number, which may change on the
        // way.
        codec.is_voice() || codec.is_telephone_event() || codec.name.eq_ignore_ascii_case("CN")
    };
    let (mut codecs, others): (Vec<Codec>, Vec<Codec>) = wanted
        .iter()
        .filter(is_relayed)
        .cloned()
        .partition(Codec::is_voice);
    for codec in [Codec::pcma(), Codec::pcmu()] {
        let number_is_free = |codec: &Codec| {
            wanted
                .iter()
                .all(|other| other.payload_type != codec.payload_type)
        };
        if !codecs.iter().any(|other| other.is_same(&codec)) && number_is_free(&codec) {
            codecs.push(codec);
        }
    }
    codecs.extend(others);
    codecs
}

/// Codecs to answer to a phone that offered `offered`, when the other phone
/// accepted `accepted`. `None` when the two cannot hear each other.
pub(super) fn accepted_by_both(offered: &[Codec], accepted: &[Codec]) -> Option<Vec<Codec>> {
    // Numbers of the first phone, settings of the second.
    let common = |wanted: fn(&Codec) -> bool| {
        accepted
            .iter()
            .filter(move |codec| wanted(codec))
            .filter_map(|theirs| {
                let ours = offered.iter().find(|ours| ours.is_same(theirs))?;
                Some(Codec {
                    parameters: theirs.parameters.clone(),
                    ..ours.clone()
                })
            })
    };
    let mut codecs: Vec<Codec> = common(Codec::is_voice).collect();
    if codecs.is_empty() && accepted.iter().any(Codec::is_g711) {
        // One phone speaks µ-law, the other A-law: the relay converts.
        codecs.extend(offered.iter().filter(|codec| codec.is_g711()).cloned());
    }
    if codecs.is_empty() {
        return None;
    }
    codecs.extend(common(|codec| !codec.is_voice()));
    Some(codecs)
}
