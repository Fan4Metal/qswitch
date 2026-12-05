//! Which language a word is in, for the automatic switch: a word typed
//! in the wrong layout, read in the layout it was typed in, is a string of
//! letter combinations the language does not have (`ghbdtn` as English,
//! `руддщ` as Russian), while the same keys read in the other layout make
//! a word. Each language has a table of letter trigrams with the cost of
//! each (`-log10` of its probability, times 16, in a byte), built by
//! `tools/make_ngrams.py` from a word frequency list and embedded here.
//! A reading of a word's keys is scored as its letters (the sum of their
//! trigrams' costs, the boundaries included) plus the signs before and
//! after them, each at the price of how often a word stands by it: so
//! `here.` reads as `here` and a period, not as no English word at all,
//! and `ghbdtn,` read in Russian as `привет,` beats `приветб`. A word is
//! taken for one typed in the wrong layout when a reading in the other
//! layout costs much less and its letters are plausible by themselves.
//! Pure, under tests with real words.

/// A language the program has a table for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Ru,
}

impl Lang {
    /// The language of a keyboard layout, by the primary language of its
    /// handle's low word; `None` for a language without a table.
    pub fn of_hkl(hkl: usize) -> Option<Lang> {
        match (hkl as u32) & 0x3FF {
            0x09 => Some(Lang::En),
            0x19 => Some(Lang::Ru),
            _ => None,
        }
    }

    /// The letters of the table, in its order; index 0 is the boundary.
    fn alphabet(self) -> &'static str {
        match self {
            Lang::En => "abcdefghijklmnopqrstuvwxyz'",
            Lang::Ru => "абвгдежзийклмнопрстуфхцчшщъыьэюяё",
        }
    }

    fn table(self) -> &'static [u8] {
        match self {
            Lang::En => include_bytes!("../data/ngrams_en.bin"),
            Lang::Ru => include_bytes!("../data/ngrams_ru.bin"),
        }
    }

    /// The index of a letter in the table (lower case), `None` for a
    /// character the language does not write with.
    fn index(self, c: char) -> Option<usize> {
        let c = c.to_lowercase().next().unwrap_or(c);
        self.alphabet().chars().position(|a| a == c).map(|i| i + 1)
    }

    /// The mean cost of a word's trigrams in this language (`-log10` of
    /// their probability), `None` when a character is not a letter of it.
    pub fn cost(self, word: &str) -> Option<f32> {
        let n = self.alphabet().chars().count() + 1;
        let table = self.table();
        let mut seq = vec![0usize, 0];
        for c in word.chars() {
            seq.push(self.index(c)?);
        }
        seq.push(0);
        if seq.len() < 3 {
            return None;
        }
        let total: u32 = seq
            .windows(3)
            .map(|w| u32::from(table[(w[0] * n + w[1]) * n + w[2]]))
            .sum();
        Some(total as f32 / (seq.len() - 2) as f32 / 16.0)
    }

    /// A reading of a word's keys as a word of this language with signs
    /// before and after it (`"привет,`); `None` when a sign stands inside
    /// the letters, or at an end where words do not have it, or there
    /// are no letters. `tools/make_ngrams.py` mirrors it (`score`).
    pub fn score(self, reading: &str) -> Option<Score> {
        let chars: Vec<char> = reading.chars().collect();
        let first = chars.iter().position(|&c| self.index(c).is_some())?;
        let last = chars.iter().rposition(|&c| self.index(c).is_some())? + 1;
        let core = &chars[first..last];
        let mut edges = 0.0;
        for &c in &chars[..first] {
            edges += lead_cost(c)?;
        }
        for &c in &chars[last..] {
            edges += tail_cost(c)?;
        }
        // A capital inside a word in lower case (`приветЭ` for `ghbdtn"`).
        if core[1..].iter().any(|c| c.is_uppercase()) && core.iter().any(|c| c.is_lowercase()) {
            edges += INNER_CAPITAL;
        }
        let word: String = core.iter().collect();
        let mean = self.cost(&word)?;
        let trigrams = core.len() + 1;
        Some(Score {
            total: mean * trigrams as f32 + edges,
            mean,
            letters: core.len(),
        })
    }
}

/// A reading of a word's keys judged as a word of a language.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Score {
    /// The letters' trigrams and the signs about them, `-log10`.
    pub total: f32,
    /// The letters' mean cost per trigram.
    pub mean: f32,
    /// How many letters.
    pub letters: usize,
}

/// What a sign before a word costs: `-log10` of how often a word has it
/// there; `None` for a sign no word stands after.
fn lead_cost(c: char) -> Option<f32> {
    Some(match c {
        '"' | '«' => 2.0,
        '(' => 2.3,
        '\'' => 2.8,
        _ => return None,
    })
}

/// What a sign after a word costs, as [`lead_cost`].
fn tail_cost(c: char) -> Option<f32> {
    Some(match c {
        ',' => 1.0,
        '.' => 1.1,
        '?' => 1.6,
        '!' => 1.7,
        ':' | '"' | '»' | '…' => 2.0,
        ';' | ')' => 2.3,
        '\'' => 2.6,
        _ => return None,
    })
}

/// A sign that may stand before a word.
pub fn is_lead(c: char) -> bool {
    lead_cost(c).is_some()
}

/// A sign that may stand after a word.
pub fn is_tail(c: char) -> bool {
    tail_cost(c).is_some()
}

/// The price of a capital inside a word in lower case.
const INNER_CAPITAL: f32 = 3.0;
/// The price of a reading that keeps a sign typed at an end of the word as
/// it is while the letters are converted (`ghbdtn.` → `привет.`): the
/// letters were typed blind, the sign by sight, which is less usual than
/// all of them blind. Per end kept. Chosen with `tools/make_ngrams.py`
/// between the words with ю or б on a sign's key at the end typed blind
/// (`pyf.` → `знаю`, right for 95 % of them) and the words typed blind
/// before a comma or a period typed by sight (`ghbdtn,` → `привет,`, 95 %;
/// `ghbdtn.` → `привет.`, 60 %: `-ю` is a common ending, and the
/// trigrams cannot tell `делаю` from `дела.`).
pub const KEEP: f32 = 1.0;
/// The same for a sign kept whose key gives a sign in the other layout
/// too (`руддщ,`: `hello,` or `hello?`): either was meant, and how often
/// words take each sign decides.
pub const KEEP_SIGN: f32 = 0.25;
/// Words with fewer letters are not converted by themselves: too little
/// to go by (`of.`, `it,`).
const MIN_LETTERS: usize = 3;

/// How sure the automatic switch must be before it converts a word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    /// Only words the language plainly cannot have.
    Cautious,
    #[default]
    Normal,
    /// Most words typed in the wrong layout, at the price of a rare
    /// wrong guess (a name, slang, an abbreviation).
    Bold,
}

impl Confidence {
    pub const ALL: [Confidence; 3] = [
        Confidence::Cautious,
        Confidence::Normal,
        Confidence::Bold,
    ];

    /// The least margin (the current reading's cost over the other's) and
    /// the greatest cost the other reading's letters may have, per
    /// trigram. Chosen with `tools/make_ngrams.py`: on words the tables
    /// have not seen, alone or with a comma or a period after them, the
    /// bold pair catches 94–99 % of the words typed in the other layout
    /// and misfires on at most 0.1 % of the words typed right; the
    /// cautious pair catches 67–99 % with no misfire.
    fn thresholds(self) -> (f32, f32) {
        match self {
            Confidence::Cautious => (2.0, 2.5),
            Confidence::Normal => (1.3, 2.5),
            Confidence::Bold => (1.0, 3.0),
        }
    }
}

/// Which reading of a word's keys in the other layout to show. `typed` is
/// the word as it stands, read in the layout it was typed in (a language
/// `cur`); `readings` are the same keys read in the other layout (a
/// language `oth`), each with its price (signs kept as typed, [`KEEP`]).
/// For the gesture (`judge` `None`) the best reading that is a word, if
/// any. For the automatic switch the best one whose letters are plausible
/// by themselves, and only when the word as typed costs more by the
/// confidence's margin per trigram, or is no word of its language at all.
/// `tools/make_ngrams.py` mirrors it (`decide`).
pub fn choose(
    typed: &str,
    cur: Lang,
    readings: &[(String, f32)],
    oth: Lang,
    judge: Option<Confidence>,
) -> Option<usize> {
    let limits = judge.map(Confidence::thresholds);
    let mut best: Option<(usize, f32)> = None;
    for (i, (text, price)) in readings.iter().enumerate() {
        let Some(score) = oth.score(text) else {
            continue;
        };
        if let Some((_, plausible)) = limits
            && (score.letters < MIN_LETTERS || score.mean > plausible)
        {
            continue;
        }
        let cost = score.total + price;
        if best.is_none_or(|(_, b)| cost < b) {
            best = Some((i, cost));
        }
    }
    let (i, cost) = best?;
    let Some((margin, _)) = limits else {
        return Some(i);
    };
    match cur.score(typed) {
        // Not a word of the current language at all.
        None => Some(i),
        Some(t) if t.total - cost > margin * (t.letters + 1) as f32 => Some(i),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same keys read in the other layout of the QWERTY/ЙЦУКЕН pair.
    fn other_reading(word: &str) -> String {
        const EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
        const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбю";
        word.chars()
            .map(|c| {
                let lower = c.to_lowercase().next().unwrap();
                let mapped = if let Some(i) = EN.find(lower) {
                    RU.chars().nth(EN[..i].chars().count()).unwrap()
                } else if let Some(i) = RU.chars().position(|r| r == lower) {
                    EN.chars().nth(i).unwrap()
                } else {
                    lower
                };
                if c.is_uppercase() {
                    mapped.to_uppercase().next().unwrap()
                } else {
                    mapped
                }
            })
            .collect()
    }

    fn wrong_layout(current: &str, other: &str, cur: Lang, oth: Lang, c: Confidence) -> bool {
        choose(current, cur, &[(other.to_owned(), 0.0)], oth, Some(c)).is_some()
    }

    fn wrong_in_en(word: &str, confidence: Confidence) -> bool {
        wrong_layout(word, &other_reading(word), Lang::En, Lang::Ru, confidence)
    }

    fn wrong_in_ru(word: &str, confidence: Confidence) -> bool {
        wrong_layout(word, &other_reading(word), Lang::Ru, Lang::En, confidence)
    }

    #[test]
    fn a_sign_after_a_word_is_no_letter_of_it() {
        // `here.` is `here` and a period, not a string with no English in
        // it (read in Russian, `рукую` looks like a word).
        for (typed, other) in [
            ("here.", "рукую"),
            ("then,", "ерутб"),
            ("little.", "дшеедую"),
            ("of.", "щаю"),
            ("it.", "шею"),
            ("more,", "ьщкуб"),
        ] {
            for c in Confidence::ALL {
                assert!(!wrong_layout(typed, other, Lang::En, Lang::Ru, c), "{typed}");
            }
        }
        // A Russian word typed blind with its sign is caught, the sign
        // read in Russian too: `ghbdtn?` is `привет,`.
        assert!(wrong_layout("ghbdtn?", "привет,", Lang::En, Lang::Ru, Confidence::Normal));
        assert!(wrong_layout("ghbdtn/", "привет.", Lang::En, Lang::Ru, Confidence::Normal));
        assert!(wrong_layout("руддщб", "hello,", Lang::Ru, Lang::En, Confidence::Normal));
    }

    #[test]
    fn the_reading_that_makes_a_word_is_chosen() {
        let pick = |typed: &str, readings: &[(&str, f32)]| {
            let readings: Vec<(String, f32)> =
                readings.iter().map(|&(s, p)| (s.to_owned(), p)).collect();
            choose(typed, Lang::En, &readings, Lang::Ru, None).map(|i| readings[i].0.clone())
        };
        // The comma typed by sight, the letters blind.
        assert_eq!(pick("ghbdtn,", &[("приветб", 0.0), ("привет,", KEEP)]).as_deref(), Some("привет,"));
        // A letter on a sign's key.
        assert_eq!(pick("pyf.", &[("знаю", 0.0), ("зна.", KEEP)]).as_deref(), Some("знаю"));
        assert_eq!(pick(",snm", &[("быть", 0.0), (",ыть", KEEP)]).as_deref(), Some("быть"));
        // A quote: a capital Э inside a word is no word.
        assert_eq!(
            pick("\"ghbdtn\"", &[("ЭприветЭ", 0.0), ("\"привет\"", 2.0 * KEEP)]).as_deref(),
            Some("\"привет\"")
        );
        assert_eq!(pick("\"nj", &[("Это", 0.0), ("\"то", KEEP)]).as_deref(), Some("Это"));
        // Signs alone are no word in any reading.
        assert_eq!(pick("//", &[("..", 0.0)]), None);
    }

    #[test]
    fn a_reading_is_letters_with_signs_about_them() {
        let plain = Lang::Ru.score("привет").unwrap();
        let comma = Lang::Ru.score("привет,").unwrap();
        assert_eq!(plain.letters, 6);
        assert!(comma.total > plain.total && comma.mean == plain.mean);
        assert!(Lang::Ru.score("(привет)").is_some());
        // Not a word's sign there, or a sign inside.
        assert!(Lang::Ru.score("привет/").is_none());
        assert!(Lang::Ru.score("при.вет").is_none());
        assert!(Lang::Ru.score(".,").is_none());
        // The apostrophe is an English letter.
        assert_eq!(Lang::En.score("don't").unwrap().letters, 5);
    }

    #[test]
    fn russian_typed_in_the_latin_layout_is_caught() {
        for word in ["ghbdtn", "rfr", "ltkf", "cgfcb,j", "ghjdthrf", "hfcrkflrf", "Ghbdtn"] {
            assert!(wrong_in_en(word, Confidence::Normal), "{word}");
        }
        assert!(wrong_in_en("hfcrkflrf", Confidence::Cautious));
        assert!(wrong_in_ru("ыщьуерштп", Confidence::Cautious));
    }

    #[test]
    fn english_typed_in_the_russian_layout_is_caught() {
        for word in ["руддщ", "зкштеа", "цщкв", "ыщьуерштп", "пщщв", "Руддщ"] {
            assert!(wrong_in_ru(word, Confidence::Normal), "{word}");
        }
    }

    #[test]
    fn words_typed_right_are_left_alone() {
        for word in ["hello", "world", "something", "the", "printf", "window", "keyboard"] {
            assert!(!wrong_in_en(word, Confidence::Bold), "{word}");
        }
        for word in ["привет", "как", "дела", "спасибо", "проверка", "раскладка", "окно"] {
            assert!(!wrong_in_ru(word, Confidence::Bold), "{word}");
        }
    }

    #[test]
    fn a_reading_with_a_foreign_character_is_no_word() {
        // "zero" in the Russian layout gives "яукщ", fine; but "qwerty"
        // read in Russian is "йцукен", a keyboard row no language has.
        assert!(!wrong_in_en("qwerty", Confidence::Bold));
        assert!(!wrong_in_ru("йцукен", Confidence::Bold));
        // A character outside both alphabets: left alone.
        assert!(!wrong_layout("abc1", "фис1", Lang::En, Lang::Ru, Confidence::Bold));
    }

    #[test]
    fn the_language_of_a_layout() {
        assert_eq!(Lang::of_hkl(0x0409_0409), Some(Lang::En));
        assert_eq!(Lang::of_hkl(0x0419_0419), Some(Lang::Ru));
        assert_eq!(Lang::of_hkl(0xF0C0_0809), Some(Lang::En));
        assert_eq!(Lang::of_hkl(0x0407_0407), None);
    }
}
