// SPDX-License-Identifier: AGPL-3.0-only
//! MusicXML repeat, ending and navigation expansion.

use super::{
    EndingKind, EndingMarker, HashMap, MAX_EXPANDED_MEASURES, MAX_MEASURES, MeasureNavigation,
    MeasureSource, MidiError, NavigationDirective, NavigationJump, Node, RepeatLoop, RepeatMarker,
    ScorePart, bad, descendants, limit,
};

fn repeat_marker(source: MeasureSource<'_, '_>) -> Result<RepeatMarker, MidiError> {
    let mut marker = RepeatMarker::default();
    let Some(music) = source.music else {
        return Ok(marker);
    };
    for barline in music
        .children()
        .filter(|node| node.is_element() && node.tag_name().name() == "barline")
    {
        let endings = barline
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "ending");
        for ending in endings {
            let numbers = ending
                .attribute("number")
                .ok_or_else(|| bad("numéro ending MusicXML absent"))?
                .split(',')
                .map(|number| {
                    number
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .filter(|number| *number > 0 && *number <= MAX_MEASURES)
                        .ok_or_else(|| bad("numéro ending MusicXML invalide ou hors limites"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if numbers.is_empty() {
                return Err(bad("numéro ending MusicXML absent"));
            }
            let kind = match ending.attribute("type") {
                Some("start") => EndingKind::Start,
                Some("stop") => EndingKind::Stop,
                Some("discontinue") => EndingKind::Discontinue,
                _ => return Err(bad("type ending MusicXML invalide")),
            };
            if marker.endings.iter().any(|previous| previous.kind == kind) {
                return Err(bad("transition ending MusicXML dupliquée dans une barre"));
            }
            marker.endings.push(EndingMarker { numbers, kind });
        }
        let mut repeats = barline
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "repeat");
        let Some(repeat) = repeats.next() else {
            continue;
        };
        if repeats.next().is_some() {
            return Err(bad("repeat MusicXML dupliqué dans une barre"));
        }
        if barline.attribute("location") == Some("middle") {
            return Err(bad("repeat au milieu d'une mesure non pris en charge"));
        }
        let direction = repeat
            .attribute("direction")
            .ok_or_else(|| bad("direction repeat MusicXML absente"))?;
        match direction {
            "forward" => {
                if barline.attribute("location").unwrap_or("right") != "left"
                    || repeat.attribute("times").is_some()
                    || repeat.attribute("after-jump").is_some()
                    || marker.forward
                {
                    return Err(bad("marqueur repeat forward MusicXML invalide"));
                }
                marker.forward = true;
            }
            "backward" => {
                if barline.attribute("location").unwrap_or("right") != "right"
                    || marker.backward_times.is_some()
                {
                    return Err(bad("marqueur repeat backward MusicXML invalide"));
                }
                if repeat
                    .attribute("after-jump")
                    .is_some_and(|value| value != "no")
                {
                    return Err(bad("repeat après saut MusicXML non pris en charge"));
                }
                let times = repeat
                    .attribute("times")
                    .map(|value| {
                        value
                            .parse::<usize>()
                            .ok()
                            .filter(|times| *times <= MAX_MEASURES)
                            .ok_or_else(|| {
                                bad("nombre de passages repeat invalide ou hors limites")
                            })
                    })
                    .transpose()?
                    .unwrap_or(2);
                if times == 0 {
                    return Err(bad("repeat à zéro passage non pris en charge"));
                }
                marker.backward_times = Some(times);
            }
            _ => return Err(bad("direction repeat MusicXML invalide")),
        }
    }
    Ok(marker)
}

fn navigation_times(sound: Node<'_, '_>, default: usize) -> Result<Vec<usize>, MidiError> {
    let Some(value) = sound.attribute("time-only") else {
        return Ok(vec![default]);
    };
    let mut times = Vec::new();
    for item in value.split(',') {
        let time = item
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|time| *time > 0 && *time <= MAX_MEASURES)
            .ok_or_else(|| bad("time-only MusicXML invalide ou hors limites"))?;
        if times.last().is_some_and(|previous| *previous >= time) {
            return Err(bad("time-only MusicXML doit être strictement croissant"));
        }
        times.push(time);
    }
    if times.is_empty() {
        return Err(bad("time-only MusicXML vide"));
    }
    Ok(times)
}

fn navigation_token(sound: Node<'_, '_>, name: &str) -> Result<Option<String>, MidiError> {
    sound
        .attribute(name)
        .map(|value| {
            let value = value.trim();
            if value.is_empty() {
                Err(bad(format!("attribut sound {name} MusicXML vide")))
            } else {
                Ok(value.to_owned())
            }
        })
        .transpose()
}

fn navigation_source(source: MeasureSource<'_, '_>) -> Result<MeasureNavigation, MidiError> {
    let mut marker = MeasureNavigation::default();
    let Some(music) = source.music else {
        return Ok(marker);
    };
    for child in music.children().filter(Node::is_element) {
        let sound_nodes = if child.tag_name().name() == "sound" {
            vec![child]
        } else if child.tag_name().name() == "direction" {
            child
                .children()
                .filter(|node| node.is_element() && node.tag_name().name() == "sound")
                .collect()
        } else {
            continue;
        };
        for sound in sound_nodes {
            let segno = navigation_token(sound, "segno")?;
            let coda = navigation_token(sound, "coda")?;
            let dacapo = match sound.attribute("dacapo") {
                None | Some("no") => false,
                Some("yes") => true,
                Some(_) => return Err(bad("attribut sound dacapo MusicXML invalide")),
            };
            let dalsegno = navigation_token(sound, "dalsegno")?;
            let tocoda = navigation_token(sound, "tocoda")?;
            let fine = match sound.attribute("fine") {
                None => false,
                Some("yes") => true,
                Some("") => return Err(bad("attribut sound fine MusicXML vide")),
                Some(value) if value.parse::<f64>().is_ok() => {
                    return Err(bad("durée numérique de sound fine non prise en charge"));
                }
                Some(_) => return Err(bad("attribut sound fine MusicXML invalide")),
            };
            let directive_count = usize::from(dacapo)
                + usize::from(dalsegno.is_some())
                + usize::from(tocoda.is_some());
            if directive_count > 1 {
                return Err(bad("plusieurs ordres de navigation sur un sound MusicXML"));
            }
            if segno.is_none() && coda.is_none() && directive_count == 0 && !fine {
                continue;
            }
            let anchor = if child.tag_name().name() == "direction" {
                child
            } else {
                sound
            };
            if !descendants(anchor, "offset").is_empty() {
                return Err(bad(
                    "offset de navigation sound MusicXML non pris en charge",
                ));
            }
            let siblings = music
                .children()
                .filter(Node::is_element)
                .collect::<Vec<_>>();
            let anchor_index = siblings
                .iter()
                .position(|sibling| *sibling == anchor)
                .ok_or_else(|| bad("ordre sound MusicXML hors de la mesure"))?;
            let is_music = |node: &Node<'_, '_>| {
                matches!(node.tag_name().name(), "note" | "backup" | "forward")
            };
            if (segno.is_some() || coda.is_some()) && siblings[..anchor_index].iter().any(is_music)
            {
                return Err(bad(
                    "cible segno/coda MusicXML non placée au début de mesure",
                ));
            }
            if (directive_count > 0 || fine) && siblings[anchor_index + 1..].iter().any(is_music) {
                return Err(bad(
                    "ordre de navigation MusicXML non placé en fin de mesure",
                ));
            }
            if segno.is_some() && sound.attribute("time-only").is_some()
                || coda.is_some() && sound.attribute("time-only").is_some()
            {
                return Err(bad("time-only sur cible segno/coda non pris en charge"));
            }
            if let Some(name) = segno {
                merge_navigation_target(&mut marker.segno, name, "segno")?;
            }
            if let Some(name) = coda {
                merge_navigation_target(&mut marker.coda, name, "coda")?;
            }
            let jump = if dacapo {
                Some((NavigationJump::DaCapo, 1))
            } else if let Some(name) = dalsegno {
                Some((NavigationJump::DalSegno(name), 1))
            } else {
                tocoda.map(|name| (NavigationJump::ToCoda(name), 2))
            };
            if let Some((jump, default_time)) = jump {
                let directive = NavigationDirective {
                    jump,
                    times: navigation_times(sound, default_time)?,
                };
                if marker.directive.replace(directive).is_some() {
                    return Err(bad("ordres de navigation dupliqués dans une mesure"));
                }
            }
            if fine {
                let times = if sound.attribute("time-only").is_some() {
                    navigation_times(sound, 1)?
                } else {
                    Vec::new()
                };
                if marker
                    .fine_times
                    .as_ref()
                    .is_some_and(|previous| previous != &times)
                {
                    return Err(bad("règles time-only Fine MusicXML contradictoires"));
                }
                marker.fine_times = Some(times);
            }
        }
    }
    Ok(marker)
}

fn merge_navigation_target(
    target: &mut Option<String>,
    value: String,
    name: &str,
) -> Result<(), MidiError> {
    if target.as_ref().is_some_and(|previous| previous != &value) {
        return Err(bad(format!("parties en désaccord sur le repère {name}")));
    }
    *target = Some(value);
    Ok(())
}

fn merge_navigation(
    target: &mut MeasureNavigation,
    incoming: MeasureNavigation,
) -> Result<(), MidiError> {
    for (slot, value, name) in [
        (&mut target.segno, incoming.segno, "segno"),
        (&mut target.coda, incoming.coda, "coda"),
    ] {
        if let Some(value) = value {
            merge_navigation_target(slot, value, name)?;
        }
    }
    if let Some(directive) = incoming.directive {
        if target
            .directive
            .as_ref()
            .is_some_and(|previous| previous != &directive)
        {
            return Err(bad("parties en désaccord sur un ordre de navigation"));
        }
        target.directive = Some(directive);
    }
    if let Some(times) = incoming.fine_times {
        if target
            .fine_times
            .as_ref()
            .is_some_and(|previous| previous != &times)
        {
            return Err(bad("parties en désaccord sur time-only Fine"));
        }
        target.fine_times = Some(times);
    }
    Ok(())
}

fn navigation_measure_order(
    score_parts: &[ScorePart<'_, '_>],
    repeated_order: &[usize],
) -> Result<Vec<usize>, MidiError> {
    let measure_count = score_parts
        .iter()
        .map(|part| part.measures.len())
        .max()
        .unwrap_or(0);
    let mut markers = vec![MeasureNavigation::default(); measure_count];
    for part in score_parts {
        for (index, source) in part.measures.iter().copied().enumerate() {
            merge_navigation(&mut markers[index], navigation_source(source)?)?;
        }
    }
    if markers.iter().all(|marker| {
        marker.segno.is_none()
            && marker.coda.is_none()
            && marker.directive.is_none()
            && marker.fine_times.is_none()
    }) {
        return Ok(repeated_order.to_vec());
    }
    let has_jump = markers.iter().any(|marker| {
        marker
            .directive
            .as_ref()
            .is_some_and(|directive| !matches!(directive.jump, NavigationJump::ToCoda(_)))
    });
    if has_jump && repeated_order != (0..measure_count).collect::<Vec<_>>() {
        return Err(bad(
            "navigation dacapo/dalsegno combinée aux repeats/endings non prise en charge",
        ));
    }

    let mut segnos = HashMap::<String, usize>::new();
    let mut codas = HashMap::<String, usize>::new();
    for (index, marker) in markers.iter().enumerate() {
        if let Some(name) = &marker.segno
            && segnos.insert(name.clone(), index).is_some()
        {
            return Err(bad("repère segno MusicXML dupliqué"));
        }
        if let Some(name) = &marker.coda
            && codas.insert(name.clone(), index).is_some()
        {
            return Err(bad("repère coda MusicXML dupliqué"));
        }
    }
    for marker in &markers {
        if let Some(directive) = &marker.directive {
            match &directive.jump {
                NavigationJump::DaCapo => {}
                NavigationJump::DalSegno(name) if segnos.contains_key(name) => {}
                NavigationJump::ToCoda(name) if codas.contains_key(name) => {}
                NavigationJump::DalSegno(_) => return Err(bad("cible dalsegno absente")),
                NavigationJump::ToCoda(_) => return Err(bad("cible tocoda absente")),
            }
        }
    }

    let mut visits = vec![0usize; measure_count];
    let mut output = Vec::new();
    let mut cursor = 0usize;
    let mut returned = false;
    let mut took_coda = false;
    let max_steps = MAX_MEASURES.saturating_mul(16);
    let mut steps = 0usize;
    while cursor < repeated_order.len() {
        steps += 1;
        if steps > max_steps || output.len() >= MAX_MEASURES {
            return Err(bad("navigation MusicXML supérieure à la limite"));
        }
        let measure = repeated_order[cursor];
        let visit = visits
            .get_mut(measure)
            .ok_or_else(|| bad("mesure de navigation invalide"))?;
        *visit += 1;
        let current_visit = *visit;
        output.push(measure);
        let marker = &markers[measure];
        if returned
            && marker
                .fine_times
                .as_ref()
                .is_some_and(|times| times.is_empty() || times.contains(&current_visit))
        {
            break;
        }
        let Some(directive) = marker
            .directive
            .as_ref()
            .filter(|directive| directive.times.contains(&current_visit))
        else {
            cursor += 1;
            continue;
        };
        match &directive.jump {
            NavigationJump::DaCapo => {
                let Some(target) = repeated_order.iter().position(|source| *source == 0) else {
                    return Err(bad("cible dacapo absente"));
                };
                cursor = target;
                returned = true;
            }
            NavigationJump::DalSegno(name) => {
                let source = segnos[name];
                let Some(target) = repeated_order.iter().position(|measure| *measure == source)
                else {
                    return Err(bad("cible segno exclue du parcours"));
                };
                cursor = target;
                returned = true;
            }
            NavigationJump::ToCoda(name) if returned && !took_coda => {
                let source = codas[name];
                let Some(target) =
                    repeated_order
                        .iter()
                        .enumerate()
                        .find_map(|(index, measure)| {
                            (index > cursor && *measure == source).then_some(index)
                        })
                else {
                    return Err(bad("cible coda non située après tocoda"));
                };
                cursor = target;
                took_coda = true;
            }
            NavigationJump::ToCoda(_) => cursor += 1,
        }
    }
    Ok(output)
}

fn repeat_measure_order(score_parts: &[ScorePart<'_, '_>]) -> Result<Vec<usize>, MidiError> {
    let measure_count = score_parts
        .iter()
        .map(|part| part.measures.len())
        .max()
        .unwrap_or(0);
    if measure_count == 0 {
        return Err(bad("parties sans mesures"));
    }
    let mut markers = vec![RepeatMarker::default(); measure_count];
    for part in score_parts {
        for (index, source) in part.measures.iter().copied().enumerate() {
            let current = repeat_marker(source)?;
            markers[index].forward |= current.forward;
            for ending in current.endings {
                if let Some(previous) = markers[index]
                    .endings
                    .iter()
                    .find(|p| p.kind == ending.kind)
                {
                    if previous != &ending {
                        return Err(bad("parties en désaccord sur les endings"));
                    }
                } else {
                    markers[index].endings.push(ending);
                }
            }
            if let Some(times) = current.backward_times {
                if markers[index]
                    .backward_times
                    .is_some_and(|previous| previous != times)
                {
                    return Err(bad("parties en désaccord sur le nombre de passages repeat"));
                }
                markers[index].backward_times = Some(times);
            }
        }
    }
    let has_repeats = markers.iter().any(|marker| {
        marker.forward || marker.backward_times.is_some() || !marker.endings.is_empty()
    });
    if !has_repeats {
        return Ok((0..measure_count).collect());
    }
    if score_parts
        .iter()
        .any(|part| part.measures.len() != measure_count)
    {
        return Err(bad("parties répétées de longueurs différentes"));
    }

    let mut open = Vec::new();
    let mut loops = Vec::new();
    for (index, marker) in markers.iter().enumerate() {
        if marker.forward {
            open.push(index);
        }
        if let Some(times) = marker.backward_times {
            let start = open.pop().unwrap_or(0);
            if start > index {
                return Err(bad("bornes repeat MusicXML inversées"));
            }
            loops.push(RepeatLoop {
                start,
                end: index,
                times,
            });
        }
    }
    if !open.is_empty() {
        return Err(bad("marqueur repeat forward sans fin"));
    }
    let mut ending_ranges = Vec::new();
    let mut active_ending: Option<(usize, Vec<usize>)> = None;
    for (index, marker) in markers.iter().enumerate() {
        for ending in &marker.endings {
            match ending.kind {
                EndingKind::Start => {
                    if active_ending.is_some() {
                        return Err(bad("endings MusicXML imbriquées ou non terminées"));
                    }
                    active_ending = Some((index, ending.numbers.clone()));
                }
                EndingKind::Stop | EndingKind::Discontinue => {
                    let Some((start, numbers)) = active_ending.take() else {
                        return Err(bad("fin ending MusicXML sans début"));
                    };
                    if numbers != ending.numbers {
                        return Err(bad("numéros de bornes ending MusicXML différents"));
                    }
                    ending_ranges.push((start, index, numbers));
                }
            }
        }
    }
    if active_ending.is_some() {
        return Err(bad("ending MusicXML sans borne de fin"));
    }
    for (start, end, _) in &ending_ranges {
        if !loops.iter().any(|repeat| {
            repeat.start <= *start
                && *start <= repeat.end.saturating_add(1)
                && *end <= repeat.end.saturating_add(1)
        }) {
            return Err(bad("ending MusicXML sans repeat parent"));
        }
    }
    let mut by_start = HashMap::new();
    let mut by_end = HashMap::new();
    for repeat in loops {
        if by_start.insert(repeat.start, repeat).is_some()
            || by_end.insert(repeat.end, repeat).is_some()
        {
            return Err(bad("marqueurs repeat MusicXML ambigus"));
        }
    }
    let mut order = Vec::new();
    let mut stack = Vec::<(RepeatLoop, usize)>::new();
    let mut completed_pass = 1usize;
    let mut index = 0;
    while index < measure_count {
        if let Some(&repeat) = by_start.get(&index)
            && stack.last().is_none_or(|(active, _)| active.start != index)
        {
            stack.push((repeat, 0));
        }
        let current_pass = stack
            .last()
            .map_or(completed_pass, |(_, passes)| passes + 1);
        let ending_start = markers[index]
            .endings
            .iter()
            .find(|ending| ending.kind == EndingKind::Start);
        let play = ending_start.is_none_or(|ending| ending.numbers.contains(&current_pass));
        if !play {
            let end = ending_ranges
                .iter()
                .find(|(start, _, numbers)| *start == index && !numbers.contains(&current_pass))
                .map(|(_, end, _)| *end)
                .ok_or_else(|| bad("ending MusicXML sautée sans borne finale"))?;
            let repeat = by_end
                .get(&end)
                .ok_or_else(|| bad("repeat backward de l'ending introuvable"))?;
            let Some((active, passes)) = stack.last_mut() else {
                return Err(bad("ending sautée hors d'une boucle repeat"));
            };
            if active.start != repeat.start || active.end != repeat.end {
                return Err(bad("repeat de l'ending sautée incohérent"));
            }
            *passes += 1;
            if *passes < repeat.times {
                index = repeat.start;
            } else {
                completed_pass = *passes;
                stack.pop();
                index = end + 1;
            }
            continue;
        }
        if play {
            order.push(index);
            if order.len() > MAX_MEASURES {
                return Err(bad("développement des repeats supérieur à la limite"));
            }
        }
        if let Some(repeat) = by_end.get(&index) {
            let Some((active, passes)) = stack.last_mut() else {
                return Err(bad("fin repeat MusicXML sans début"));
            };
            if active.start != repeat.start || active.end != repeat.end {
                return Err(bad("imbrication repeat MusicXML incohérente"));
            }
            *passes += 1;
            if *passes < repeat.times {
                index = repeat.start;
            } else {
                completed_pass = *passes;
                stack.pop();
                index += 1;
            }
        } else {
            index += 1;
        }
    }
    if !stack.is_empty() {
        return Err(bad("repeat MusicXML non terminé"));
    }
    Ok(order)
}

pub(super) fn expand_score_repeats(score_parts: &mut [ScorePart<'_, '_>]) -> Result<(), MidiError> {
    let repeated_order = repeat_measure_order(score_parts)?;
    let order = navigation_measure_order(score_parts, &repeated_order)?;
    if order.len().saturating_mul(score_parts.len()) > MAX_EXPANDED_MEASURES {
        return Err(limit("nombre de mesures après répétitions"));
    }
    for part in score_parts {
        let source = part.measures.clone();
        part.measures = order
            .iter()
            .map(|&index| {
                source
                    .get(index)
                    .copied()
                    .ok_or_else(|| bad("Nombre de mesures incohérent entre les parties MusicXML"))
            })
            .collect::<Result<Vec<_>, _>>()?;
    }
    Ok(())
}
