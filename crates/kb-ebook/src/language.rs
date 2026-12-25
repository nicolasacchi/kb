//! The language of a text, told by its small words.
//!
//! A Kindle picks its dictionary and its hyphenation by the language of the
//! book, so a wrong answer is worse than none: [`detect`] answers only when
//! one language is clearly ahead.

/// Words looked at. More would not change the answer.
const MAX_WORDS: usize = 20_000;
/// Fewer small words than this say nothing.
const MIN_HITS: usize = 10;

/// The most frequent function words of each language, lower case. A word may
/// stand in several lists: it then counts for each, and the others decide.
const LANGUAGES: [(&str, &[&str]); 6] = [
    (
        "it",
        &[
            "di", "che", "il", "la", "e", "non", "un", "una", "per", "in", "è", "si", "del",
            "della", "con", "sono", "gli", "le", "i", "lo", "ma", "come", "da", "al", "nel", "più",
            "alla", "dei", "delle", "era", "ha", "l", "anche", "questo", "se", "mi", "dal",
            "nella", "suo", "sua",
        ],
    ),
    (
        "en",
        &[
            "the", "of", "and", "to", "in", "a", "is", "that", "it", "was", "for", "on", "are",
            "as", "with", "his", "they", "be", "at", "this", "have", "from", "or", "had", "by",
            "but", "not", "what", "all", "were", "we", "when", "your", "can", "he", "she", "you",
            "an", "which", "her",
        ],
    ),
    (
        "es",
        &[
            "de", "que", "el", "la", "y", "en", "un", "una", "los", "las", "del", "se", "no",
            "por", "con", "para", "es", "lo", "como", "más", "pero", "su", "al", "sus", "le", "ya",
            "o", "este", "ha", "a", "porque", "esta", "entre", "cuando", "muy", "sin", "sobre",
            "también", "me", "había",
        ],
    ),
    (
        "fr",
        &[
            "de", "la", "le", "et", "les", "des", "en", "un", "une", "du", "que", "est", "pour",
            "qui", "dans", "il", "elle", "à", "ne", "pas", "ce", "sur", "au", "plus", "par", "je",
            "se", "avec", "son", "sa", "ses", "sont", "mais", "comme", "ou", "nous", "vous", "l",
            "d", "était",
        ],
    ),
    (
        "de",
        &[
            "der", "die", "und", "in", "den", "von", "zu", "das", "mit", "sich", "des", "auf",
            "für", "ist", "im", "dem", "nicht", "ein", "eine", "als", "auch", "es", "an", "er",
            "sie", "hat", "aus", "bei", "war", "nach", "wird", "sind", "noch", "wie", "einer",
            "um", "am", "ich", "aber", "einen",
        ],
    ),
    (
        "pt",
        &[
            "de", "que", "o", "a", "e", "do", "da", "em", "um", "uma", "os", "as", "no", "na",
            "não", "para", "com", "por", "mais", "dos", "das", "se", "como", "mas", "foi", "ao",
            "ele", "seu", "sua", "ou", "quando", "muito", "nos", "já", "está", "eu", "também", "é",
            "pelo", "pela",
        ],
    ),
];

/// The language of a text given in pieces, or `None` when it is not clear.
pub(crate) fn detect<'a>(pieces: impl Iterator<Item = &'a str>) -> Option<&'static str> {
    let mut hits = [0usize; LANGUAGES.len()];
    let mut words = 0usize;
    let mut lower = String::new();
    // An apostrophe ends a word: "l'acqua" is an article and a noun.
    for word in pieces
        .flat_map(|piece| piece.split(|c: char| !c.is_alphabetic()))
        .filter(|word| !word.is_empty())
        .take(MAX_WORDS)
    {
        words += 1;
        lower.clear();
        lower.extend(word.chars().flat_map(char::to_lowercase));
        for (count, (_, small)) in hits.iter_mut().zip(&LANGUAGES) {
            *count += usize::from(small.contains(&lower.as_str()));
        }
    }
    let (best, &most) = hits.iter().enumerate().max_by_key(|&(_, count)| count)?;
    let second = hits
        .iter()
        .enumerate()
        .filter(|&(at, _)| at != best)
        .map(|(_, &count)| count)
        .max()?;
    // In a text of its own language more than a quarter of the words are in
    // the list; a cousin language reaches about half of that.
    let enough = most >= MIN_HITS && most * 100 >= words * 15;
    let clear = most * 10 >= second * 13;
    (enough && clear).then_some(LANGUAGES[best].0)
}

/// The text of a page without its tags and its code. A `>` inside an attribute
/// lets a few words of that attribute through, which changes no answer.
pub(crate) fn text_of(xhtml: &str) -> impl Iterator<Item = &str> {
    let mut code = false;
    xhtml.split('<').filter_map(move |piece| {
        let Some((tag, text)) = piece.split_once('>') else {
            return Some(piece);
        };
        if tag.starts_with("pre") {
            code = true;
        } else if tag.starts_with("/pre") {
            code = false;
        }
        (!code).then_some(text)
    })
}

/// The heading of the table of contents.
pub(crate) fn contents(language: &str) -> &'static str {
    match primary(language).to_ascii_lowercase().as_str() {
        "it" => "Indice",
        "es" | "pt" => "Índice",
        "fr" => "Table des matières",
        "de" => "Inhalt",
        _ => "Contents",
    }
}

fn primary(tag: &str) -> &str {
    tag.split('-').next().unwrap_or(tag)
}

/// Has it the shape of a BCP 47 tag (`it`, `en-GB`)?
pub(crate) fn is_tag(tag: &str) -> bool {
    let first = primary(tag);
    (2..=3).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_alphabetic())
        && tag.split('-').skip(1).all(|part| {
            (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(text: &str) -> Option<&'static str> {
        detect(std::iter::once(text))
    }

    #[test]
    fn a_paragraph_is_enough_to_tell_the_language() {
        let texts = [
            (
                "it",
                "Elmer scese alla riva e non disse che il mare era salito. L'acqua era fredda, \
                 ma la barca di Egon sembrava più vicina, e per un momento gli parve che non ci \
                 fosse una ragione per tornare a casa con la rete vuota.",
            ),
            (
                "en",
                "Elmer walked to the shore and did not say that the sea had come up in the night. \
                 It was cold, but the boat was closer than he had thought, and for a moment he \
                 was sure that they could be home by noon.",
            ),
            (
                "es",
                "Elmer bajó a la orilla y no dijo que el mar había subido por la noche. El agua \
                 estaba fría, pero la barca de Egon parecía más cerca, y por un momento pensó que \
                 no había una razón para volver a la casa con las redes vacías.",
            ),
            (
                "fr",
                "Elmer descendit sur la rive et ne dit pas que la mer était montée dans la nuit. \
                 L'eau était froide, mais la barque de son ami semblait plus proche, et pour un \
                 moment il pensa que les filets ne seraient pas vides.",
            ),
            (
                "de",
                "Elmer ging an das Ufer und sagte nicht, dass die See in der Nacht gestiegen war. \
                 Es war kalt, aber das Boot lag näher als er dachte, und für einen Augenblick \
                 glaubte er, dass sie mit dem Netz nach Hause kommen.",
            ),
            (
                "pt",
                "Elmer desceu para a margem e não disse que o mar tinha subido com a noite. A \
                 água estava fria, mas o barco do Egon parecia mais perto, e por um momento ele \
                 pensou que não havia uma razão para voltar com as redes vazias.",
            ),
        ];
        for (language, text) in texts {
            assert_eq!(told(text), Some(language), "{text}");
        }
    }

    #[test]
    fn a_short_or_mixed_text_stays_open() {
        assert_eq!(told(""), None);
        assert_eq!(told("Elmer e Egon, il ponte."), None);
        assert_eq!(told(&"Zug 12 Kabel Relais Motor ".repeat(50)), None);
        let mixed = "the of and to in is that was for on di che il non per del della sono gli ma";
        assert_eq!(told(mixed), None);
    }

    #[test]
    fn tags_and_code_are_not_text() {
        let page =
            "<p class=\"first\">Uno <em>due</em></p><pre><code>for x in y</code></pre><p>tre</p>";
        assert_eq!(
            text_of(page)
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>(),
            ["Uno", "duetre"]
        );
    }

    #[test]
    fn the_contents_are_called_by_the_language_of_the_book() {
        assert_eq!(contents("it"), "Indice");
        assert_eq!(contents("pt-BR"), "Índice");
        assert_eq!(contents("nl"), "Contents");
    }

    #[test]
    fn language_tags() {
        for good in ["it", "en-GB", "zh-Hant-TW"] {
            assert!(is_tag(good), "{good}");
        }
        for bad in ["", "italiano", "i", "en_GB", "en-", "it\"><x"] {
            assert!(!is_tag(bad), "{bad}");
        }
    }
}
