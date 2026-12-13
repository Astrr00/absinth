//! The title's 55 console achievements (1,000 Gamerscore across 54 base
//! achievements plus the completionist achievement `xbox_id = 1000`), their
//! progress calculation matching `CAchievementMgr::UpdateAchievementProgress`,
//! and their persistent `achievements.json` store under the title's data
//! folder (`7952987A/achievements.json`).

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const TITLE_DIR: &str = "7952987A";
pub const FILE_NAME: &str = "achievements.json";
pub const COUNT: usize = 55;
pub const TOTAL_GAMERSCORE: u16 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Platinum,
    Gold,
    Silver,
    Bronze,
}

impl Tier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Platinum => "platinum",
            Self::Gold => "gold",
            Self::Silver => "silver",
            Self::Bronze => "bronze",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AchievementMeta {
    /// Slot `0..=54` in the title's `g_Achievements` table (`title+0x7134028`).
    pub index: u8,
    /// Xbox Live achievement ID (`1000` for slot 0, `1..=54` for slots 1..=54).
    pub xbox_id: u32,
    /// `atStringHash` identifier in the title's `g_Achievements` table (`0` for slot 0).
    pub name_hash: u32,
    /// Integer target count in `g_Achievements[index].max_progress` (`+0x1C`).
    pub max_progress: u32,
    /// Xbox Gamerscore value (`0..=100`, totaling `1,000`).
    pub gamerscore: u16,
    /// Console trophy/achievement tier.
    pub tier: Tier,
    /// Hidden by default on Xbox Series X|S / PS5 until unlocked or revealed.
    pub secret: bool,
    pub title_en: &'static str,
    pub desc_en: &'static str,
    pub title_de: &'static str,
    pub desc_de: &'static str,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AchievementProgress {
    pub progress: u32,
    pub percent: u32,
    pub unlocked: bool,
    pub unlocked_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AchievementStore {
    pub entries: [AchievementProgress; COUNT],
}

impl Default for AchievementStore {
    fn default() -> Self {
        Self {
            entries: [AchievementProgress::default(); COUNT],
        }
    }
}

pub const ACHIEVEMENTS: [AchievementMeta; COUNT] = [
    AchievementMeta {
        index: 0,
        xbox_id: 1000,
        name_hash: 0x0000_0000,
        max_progress: 1,
        gamerscore: 0,
        tier: Tier::Platinum,
        secret: false,
        title_en: "Vice Got a Price!",
        desc_en: "Congratulations! You're a Leonida Legend.",
        title_de: "Vice Got a Price!",
        desc_de: "Herzlichen Glückwunsch! Du bist eine Leonida-Legende.",
    },
    AchievementMeta {
        index: 1,
        xbox_id: 1,
        name_hash: 0xAF85_0E8D,
        max_progress: 1,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Just Like Paradise",
        desc_en: "Complete \"Gone Fishing\".",
        title_de: "Just Like Paradise",
        desc_de: "Schließe „Angeltour“ ab.",
    },
    AchievementMeta {
        index: 2,
        xbox_id: 2,
        name_hash: 0xBD49_AA16,
        max_progress: 1,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Paradise Lost",
        desc_en: "Complete Chapter 1.",
        title_de: "Paradise Lost",
        desc_de: "Schließe Kapitel 1 ab.",
    },
    AchievementMeta {
        index: 3,
        xbox_id: 3,
        name_hash: 0x2125_7204,
        max_progress: 1,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: true,
        title_en: "T**s Ass Drug Money",
        desc_en: "Complete Chapter 2.",
        title_de: "T****n, Ärsche & Drogengeld",
        desc_de: "Schließe Kapitel 2 ab.",
    },
    AchievementMeta {
        index: 4,
        xbox_id: 4,
        name_hash: 0x13A0_D6FB,
        max_progress: 1,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Vice City, Baby!",
        desc_en: "Complete Chapter 3.",
        title_de: "Vice City, Baby!",
        desc_de: "Schließe Kapitel 3 ab.",
    },
    AchievementMeta {
        index: 5,
        xbox_id: 5,
        name_hash: 0x45CB_3B4F,
        max_progress: 1,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Top Of The World, Ma",
        desc_en: "Complete Chapter 4.",
        title_de: "Die Welt gehört uns, Ma",
        desc_de: "Schließe Kapitel 4 ab.",
    },
    AchievementMeta {
        index: 6,
        xbox_id: 6,
        name_hash: 0x3639_9C2C,
        max_progress: 1,
        gamerscore: 50,
        tier: Tier::Gold,
        secret: true,
        title_en: "You Gotta Know When to Get Off",
        desc_en: "Complete the final mission.",
        title_de: "Du musst wissen, wann du abspringen musst",
        desc_de: "Schließe die letzte Mission ab.",
    },
    AchievementMeta {
        index: 7,
        xbox_id: 7,
        name_hash: 0xD88D_E0DA,
        max_progress: 1,
        gamerscore: 10,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Trust",
        desc_en: "Complete \"Breakfast Run\".",
        title_de: "Volles Vertrauen",
        desc_de: "Schließe „Frühstück to go“ ab.",
    },
    AchievementMeta {
        index: 8,
        xbox_id: 8,
        name_hash: 0xCADB_4575,
        max_progress: 1,
        gamerscore: 25,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Break the Bank",
        desc_en: "Complete \"The Cartel Heist\".",
        title_de: "Sprenge die Bank",
        desc_de: "Schließe „Der Kartellüberfall“ ab.",
    },
    AchievementMeta {
        index: 9,
        xbox_id: 9,
        name_hash: 0xFD1B_A9F1,
        max_progress: 1,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Family Matters",
        desc_en: "Complete \"Child's Play\".",
        title_de: "Familienangelegenheiten",
        desc_de: "Schließe „Kinderspiel“ ab.",
    },
    AchievementMeta {
        index: 10,
        xbox_id: 10,
        name_hash: 0x3C69_0B8E,
        max_progress: 1,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: true,
        title_en: "DWNFALL",
        desc_en: "Complete \"Headliners\".",
        title_de: "DWNFALL",
        desc_de: "Schließe „Headliners“ ab.",
    },
    AchievementMeta {
        index: 11,
        xbox_id: 11,
        name_hash: 0x2241_D73C,
        max_progress: 1,
        gamerscore: 25,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Hi-Jacked",
        desc_en: "Complete \"VCIA Takedown\".",
        title_de: "Hi-Jacked",
        desc_de: "Schließe „VCIA-Showdown“ ab.",
    },
    AchievementMeta {
        index: 12,
        xbox_id: 12,
        name_hash: 0xCABD_2838,
        max_progress: 1,
        gamerscore: 25,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Snow Storm",
        desc_en: "Complete \"Operation Savage Glory\".",
        title_de: "Der Schneesturm",
        desc_de: "Schließe „Operation: Savage Glory“ ab.",
    },
    AchievementMeta {
        index: 13,
        xbox_id: 13,
        name_hash: 0x8B8E_2C87,
        max_progress: 100,
        gamerscore: 100,
        tier: Tier::Gold,
        secret: false,
        title_en: "A Long Road",
        desc_en: "Attain 100% Completion.",
        title_de: "A Long Road",
        desc_de: "Schließe das Spiel zu 100 % ab.",
    },
    AchievementMeta {
        index: 14,
        xbox_id: 14,
        name_hash: 0xBF71_9465,
        max_progress: 250,
        gamerscore: 40,
        tier: Tier::Silver,
        secret: false,
        title_en: "Cunning Stunts",
        desc_en: "Complete 250 Stunts.",
        title_de: "Cunning Stunts",
        desc_de: "Schließe 250 Stunts ab.",
    },
    AchievementMeta {
        index: 15,
        xbox_id: 15,
        name_hash: 0x2778_E472,
        max_progress: 9,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Master of None",
        desc_en: "Try each type of activity once.",
        title_de: "Von allem etwas",
        desc_de: "Versuche dich an jeder Aktivität.",
    },
    AchievementMeta {
        index: 16,
        xbox_id: 16,
        name_hash: 0x1588_4091,
        max_progress: 42,
        gamerscore: 40,
        tier: Tier::Silver,
        secret: false,
        title_en: "The Shootist",
        desc_en: "Earn a gold medal in all Shooting Range challenges.",
        title_de: "Der Scharfschütze",
        desc_de: "Erhalte eine Goldmedaille in allen Schießstand-Herausforderungen.",
    },
    AchievementMeta {
        index: 17,
        xbox_id: 17,
        name_hash: 0x62EB_DB5B,
        max_progress: 14,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Top Fun",
        desc_en: "Win a Top Fun Drone Race at every location.",
        title_de: "Top Fun",
        desc_de: "Gewinne ein Top-Fun-Drohnenrennen an jedem Standort.",
    },
    AchievementMeta {
        index: 18,
        xbox_id: 18,
        name_hash: 0xF925_07CB,
        max_progress: 20,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Earn Cash, Not Kudos",
        desc_en: "Win 20 different races.",
        title_de: "Cash, nicht Kudos",
        desc_de: "Gewinne 20 verschiedene Rennen.",
    },
    AchievementMeta {
        index: 19,
        xbox_id: 19,
        name_hash: 0x44AE_9EE1,
        max_progress: 1,
        gamerscore: 10,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Baited My Tackle",
        desc_en: "Beat Cal in a fishing challenge.",
        title_de: "Aalflüsterer",
        desc_de: "Schlage Cal in einer Angelherausforderung.",
    },
    AchievementMeta {
        index: 20,
        xbox_id: 20,
        name_hash: 0x71DF_7942,
        max_progress: 1,
        gamerscore: 10,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Stick Fiddler",
        desc_en: "Complete an arcade game.",
        title_de: "Joystickakrobat",
        desc_de: "Schließe ein Videospiel ab.",
    },
    AchievementMeta {
        index: 21,
        xbox_id: 21,
        name_hash: 0xD6A0_1A0D,
        max_progress: 1,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Road to Rehabilitation",
        desc_en: "Complete the final mission for Andy.",
        title_de: "Der Weg zur Besserung",
        desc_de: "Schließe die letzte Mission für Andy ab.",
    },
    AchievementMeta {
        index: 22,
        xbox_id: 22,
        name_hash: 0x0918_FEFE,
        max_progress: 1,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: true,
        title_en: "This Was No Boat Accident",
        desc_en: "Complete the final mission for Kenton.",
        title_de: "Das war kein Bootsunfall",
        desc_de: "Schließe die letzte Mission für Kenton ab.",
    },
    AchievementMeta {
        index: 23,
        xbox_id: 23,
        name_hash: 0xEA51_C170,
        max_progress: 1,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: true,
        title_en: "The Lone Rider",
        desc_en: "Complete the final mission for Billy.",
        title_de: "Der letzte Biker",
        desc_de: "Schließe die letzte Mission für Billy ab.",
    },
    AchievementMeta {
        index: 24,
        xbox_id: 24,
        name_hash: 0x69DC_408B,
        max_progress: 8,
        gamerscore: 30,
        tier: Tier::Silver,
        secret: false,
        title_en: "Strangers & Freaks",
        desc_en: "Complete 8 mission strands for strangers across Leonida.",
        title_de: "Fremde & Freaks",
        desc_de: "Schließe acht Missionsstränge für Fremde in Leonida ab.",
    },
    AchievementMeta {
        index: 25,
        xbox_id: 25,
        name_hash: 0x9C98_25FE,
        max_progress: 1,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Supply & Demand",
        desc_en: "Complete the final mission for Randy.",
        title_de: "Angebot & Nachfrage",
        desc_de: "Schließe die letzte Mission für Randy ab.",
    },
    AchievementMeta {
        index: 26,
        xbox_id: 26,
        name_hash: 0x8DFF_08CC,
        max_progress: 1,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Spin On This!",
        desc_en: "Complete the final mission for Tyrone.",
        title_de: "Spin On This!",
        desc_de: "Schließe die letzte Mission für Tyrone ab.",
    },
    AchievementMeta {
        index: 27,
        xbox_id: 27,
        name_hash: 0x8450_C383,
        max_progress: 18,
        gamerscore: 10,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Positive Mental Attitude",
        desc_en: "Meditate at every meditation spot across Leonida.",
        title_de: "Positive Einstellung",
        desc_de: "Meditiere an allen Meditationsorten in Leonida.",
    },
    AchievementMeta {
        index: 28,
        xbox_id: 28,
        name_hash: 0xCBE6_D2AE,
        max_progress: 1,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Fair Game",
        desc_en: "Hunt a unique animal for Bret.",
        title_de: "Freiwild",
        desc_de: "Jage ein einzigartiges Tier für Bret.",
    },
    AchievementMeta {
        index: 29,
        xbox_id: 29,
        name_hash: 0x6A1D_0F1C,
        max_progress: 3,
        gamerscore: 30,
        tier: Tier::Silver,
        secret: false,
        title_en: "Don't Touch My Deck",
        desc_en: "Complete 3 Collectible Card sets.",
        title_de: "Finger weg von meinem Deck",
        desc_de: "Komplettiere drei Sammelkartensätze.",
    },
    AchievementMeta {
        index: 30,
        xbox_id: 30,
        name_hash: 0xAD79_95D4,
        max_progress: 100,
        gamerscore: 30,
        tier: Tier::Silver,
        secret: false,
        title_en: "You WAiNKer!",
        desc_en: "WAiNK at 100 locations.",
        title_de: "Du WAiNKer!",
        desc_de: "WAiNKe an 100 Orten.",
    },
    AchievementMeta {
        index: 31,
        xbox_id: 31,
        name_hash: 0xDDA8_7631,
        max_progress: 50,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: false,
        title_en: "One Last Thing",
        desc_en: "Complete 50 Challenges.",
        title_de: "Noch eine Sache",
        desc_de: "Schließe 50 Herausforderungen ab.",
    },
    AchievementMeta {
        index: 32,
        xbox_id: 32,
        name_hash: 0xDCAA_0171,
        max_progress: 1,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Hot Together",
        desc_en: "Lose a 4-star Wanted Level with your partner and escape the heat.",
        title_de: "Hot Together",
        desc_de: "Werde mit deinem Partner ein 4-Sterne-Fahndungslevel und die Aufmerksamkeit los.",
    },
    AchievementMeta {
        index: 33,
        xbox_id: 33,
        name_hash: 0x4BE1_DFE3,
        max_progress: 1,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Retail Therapy",
        desc_en: "Rob 3 shops back-to-back with your partner without losing your Wanted Level.",
        title_de: "Frustshoppen",
        desc_de: "Raube mit deinem Partner drei Geschäfte in Folge aus, ohne deinen Fahndungslevel loszuwerden.",
    },
    AchievementMeta {
        index: 34,
        xbox_id: 34,
        name_hash: 0x39C8_3BB0,
        max_progress: 100,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Whip It Good",
        desc_en: "Discover 100 vehicles.",
        title_de: "Von 0 auf 100",
        desc_de: "Entdecke 100 Fahrzeuge.",
    },
    AchievementMeta {
        index: 35,
        xbox_id: 35,
        name_hash: 0xB56D_32F8,
        max_progress: 1,
        gamerscore: 10,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Gunslinger",
        desc_en: "Take down 5 enemies in a single use of Combat Focus.",
        title_de: "Revolverheld",
        desc_de: "Erledige während einer einzelnen Aktivierung des Fokusmodus im Kampf 5 Gegner.",
    },
    AchievementMeta {
        index: 36,
        xbox_id: 36,
        name_hash: 0xA373_0F04,
        max_progress: 1,
        gamerscore: 10,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Catch Me If You Can",
        desc_en: "Make an unscheduled departure at VCIA.",
        title_de: "Catch Me If You Can",
        desc_de: "Mache einen außerplanmäßigen Abflug am VCIA.",
    },
    AchievementMeta {
        index: 37,
        xbox_id: 37,
        name_hash: 0x12EA_6DF1,
        max_progress: 1,
        gamerscore: 10,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Challenging Tank",
        desc_en: "Kinda hot in these Rhinos.",
        title_de: "Panzer-Challenge",
        desc_de: "Irgendwie heiß in diesen Rhinos.",
    },
    AchievementMeta {
        index: 38,
        xbox_id: 38,
        name_hash: 0x008A_C932,
        max_progress: 1,
        gamerscore: 10,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Sneakthief",
        desc_en: "Rob a jewelry store without being detected.",
        title_de: "Diebische Elster",
        desc_de: "Raube ein Juweliergeschäft aus, ohne entdeckt zu werden.",
    },
    AchievementMeta {
        index: 39,
        xbox_id: 39,
        name_hash: 0x5C81_8122,
        max_progress: 5,
        gamerscore: 40,
        tier: Tier::Silver,
        secret: false,
        title_en: "Maximum Withdrawal",
        desc_en: "Rob 5 Bank Vaults and escape.",
        title_de: "Maximale Abhebung",
        desc_de: "Raube fünf Tresorräume von Banken aus und entkomme.",
    },
    AchievementMeta {
        index: 40,
        xbox_id: 40,
        name_hash: 0xCA20_5C52,
        max_progress: 1,
        gamerscore: 10,
        tier: Tier::Bronze,
        secret: false,
        title_en: "A Classic Blitz Play",
        desc_en: "Rob an Armored Truck and escape.",
        title_de: "Eine klassische Blitzaktion",
        desc_de: "Raube einen gepanzerten Transporter aus und entkomme.",
    },
    AchievementMeta {
        index: 41,
        xbox_id: 41,
        name_hash: 0x713A_950B,
        max_progress: 52,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: false,
        title_en: "The Goodtime State",
        desc_en: "Explore all of Leonida.",
        title_de: "Der Goodtime State",
        desc_de: "Erkunde ganz Leonida.",
    },
    AchievementMeta {
        index: 42,
        xbox_id: 42,
        name_hash: 0xAA5D_8750,
        max_progress: 9,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Pest Control",
        desc_en: "Rob an Illegal Operation belonging to each gang.",
        title_de: "Schädlingsbekämpfung",
        desc_de: "Raube eine illegale Operation jeder Gang aus.",
    },
    AchievementMeta {
        index: 43,
        xbox_id: 43,
        name_hash: 0xB867_2363,
        max_progress: 1,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: true,
        title_en: "In The Beginning…",
        desc_en: "Enjoy a cocktail with a view on Ocean Beach.",
        title_de: "Am Anfang …",
        desc_de: "Genieße einen Cocktail mit Ausblick am Ocean Beach.",
    },
    AchievementMeta {
        index: 44,
        xbox_id: 44,
        name_hash: 0xD500_5C95,
        max_progress: 1,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Capital Offense",
        desc_en: "Smash your way out of a vehicle showroom in classic style.",
        title_de: "Capital Offense",
        desc_de: "Zerschmettere dir deinen Weg aus einem Fahrzeug-Showroom nach draußen, auf die klassische Art.",
    },
    AchievementMeta {
        index: 45,
        xbox_id: 45,
        name_hash: 0xE2C2_F81A,
        max_progress: 1,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Let's Go Bowling",
        desc_en: "Follow-through at the Kolt & Associates' bowling alley.",
        title_de: "Lass uns bowlen gehen",
        desc_de: "Ziehe die Sache bei der Bowlingbahn von Kolt & Associates durch.",
    },
    AchievementMeta {
        index: 46,
        xbox_id: 46,
        name_hash: 0xD51B_5CC7,
        max_progress: 1,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Personal Best",
        desc_en: "A partnership with mass appeal.",
        title_de: "Persönliche Bestleistung",
        desc_de: "Eine Partnerschaft, die die Masse anspricht.",
    },
    AchievementMeta {
        index: 47,
        xbox_id: 47,
        name_hash: 0xE37D_F98C,
        max_progress: 500,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Actions Speak Louder",
        desc_en: "Choices made (for better or worse).",
        title_de: "Taten sagen mehr als Worte",
        desc_de: "Kann man machen (muss man aber nicht).",
    },
    AchievementMeta {
        index: 48,
        xbox_id: 48,
        name_hash: 0xF13A_1508,
        max_progress: 1,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Bad Luck, I Guess",
        desc_en: "Second time's the charm.",
        title_de: "Weil's dumm gelaufen ist",
        desc_de: "Beim zweiten Mal klappt's.",
    },
    AchievementMeta {
        index: 49,
        xbox_id: 49,
        name_hash: 0x01F9_B687,
        max_progress: 1,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: true,
        title_en: "The Truth Is Out There",
        desc_en: "What the hell just happened?",
        title_de: "Die Wahrheit ist da draußen",
        desc_de: "Was ist da gerade passiert?",
    },
    AchievementMeta {
        index: 50,
        xbox_id: 50,
        name_hash: 0x37BC_A20C,
        max_progress: 1,
        gamerscore: 5,
        tier: Tier::Bronze,
        secret: true,
        title_en: "Ten Pin",
        desc_en: "Bowl 'em over with a melee drive-by.",
        title_de: "Strike",
        desc_de: "Bowle sie mit einem Nahkampf-Drive-by um.",
    },
    AchievementMeta {
        index: 51,
        xbox_id: 51,
        name_hash: 0xBF08_95B1,
        max_progress: 250_000,
        gamerscore: 20,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Dime on the Dollar",
        desc_en: "Earn $250,000 laundering Marked Bills through your contacts.",
        title_de: "Kleinvieh macht auch Mist",
        desc_de: "Verdiene 250.000 $, indem du über deine Kontakte markierte Scheine wäschst.",
    },
    AchievementMeta {
        index: 52,
        xbox_id: 52,
        name_hash: 0x04A5_A0CE,
        max_progress: 100_000,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Treat Yo Self",
        desc_en: "Spend $100,000 across all shops.",
        title_de: "Gönn dir",
        desc_de: "Gib in Geschäften 100.000 $ aus.",
    },
    AchievementMeta {
        index: 53,
        xbox_id: 53,
        name_hash: 0x72CD_FD39,
        max_progress: 8,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: false,
        title_en: "Little Boxes",
        desc_en: "Purchase all garage properties.",
        title_de: "Little Boxes",
        desc_de: "Kaufe alle Garagen.",
    },
    AchievementMeta {
        index: 54,
        xbox_id: 54,
        name_hash: 0x25E8_6353,
        max_progress: 10,
        gamerscore: 15,
        tier: Tier::Bronze,
        secret: false,
        title_en: "On the Spot",
        desc_en: "Register 10 vehicles to the Scooter Bros app.",
        title_de: "Kommt sofort, Bro",
        desc_de: "Registriere zehn Fahrzeuge in der Scooter-Bros-App.",
    },
];

/// Path to `achievements.json` inside a `LARP_DATA_DIR` (`<data_dir>/7952987A/achievements.json`).
pub fn file_in_data_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(TITLE_DIR).join(FILE_NAME)
}

/// Slot index `0..=54` for an Xbox achievement ID (`1000` -> `0`, `1..=54` -> `1..=54`).
pub fn index_for_xbox_id(xbox_id: u32) -> Option<usize> {
    match xbox_id {
        1000 => Some(0),
        1..=54 => Some(xbox_id as usize),
        _ => None,
    }
}

/// Exact percentage calculation matching `title+0x3DBA360`:
/// `100` when `current == max` (neither NaN) or `current >= max > 0`;
/// otherwise `floor(clamp(current * 100 / max, 0, 100))`.
pub fn compute_percent(current: f32, max: f32) -> u32 {
    if current.is_nan() || max.is_nan() {
        return 0;
    }
    if current == max || (max > 0.0 && current >= max) {
        return 100;
    }
    if max <= 0.0 || current <= 0.0 {
        return 0;
    }
    (((current * 100.0) / max).clamp(0.0, 100.0).floor()) as u32
}

/// Exact integer progress calculation matching `title+0x220C477..0x220C4C6`.
pub fn compute_progress(current: f32, max: f32, max_progress: u32, percent: u32) -> u32 {
    let max_progress = max_progress.max(1);
    if percent >= 100 {
        return max_progress;
    }
    if max_progress < 2 || max <= 0.0 || current <= 0.0 || current.is_nan() || max.is_nan() {
        return 0;
    }
    let scaled = ((max_progress as f32) * current / max) as i64;
    scaled.clamp(0, i64::from(max_progress - 1)) as u32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateOutcome {
    pub changed: bool,
    pub newly_unlocked: bool,
    pub platinum_unlocked: bool,
}

impl AchievementStore {
    /// Applies a progress update to `index` (`0..COUNT`), monotonically raising
    /// `progress`, `percent`, and `unlocked`, and automatically awarding slot 0
    /// ("Vice Got a Price!") once all slots `1..COUNT` are unlocked.
    pub fn apply_update(
        &mut self,
        index: usize,
        current: f32,
        max: f32,
        max_progress: u32,
        now_unix_secs: u64,
    ) -> Option<UpdateOutcome> {
        if index >= COUNT {
            return None;
        }
        let max_progress = max_progress.max(1);
        let percent = compute_percent(current, max);
        let progress = compute_progress(current, max, max_progress, percent);
        let entry = &mut self.entries[index];

        let mut changed = false;
        let mut newly_unlocked = false;

        if percent >= 100 && !entry.unlocked {
            entry.unlocked = true;
            entry.percent = 100;
            entry.progress = max_progress;
            if entry.unlocked_at.is_none() {
                entry.unlocked_at = Some(now_unix_secs);
            }
            changed = true;
            newly_unlocked = true;
        } else if !entry.unlocked {
            if progress > entry.progress {
                entry.progress = progress;
                changed = true;
            }
            if percent > entry.percent {
                entry.percent = percent;
                changed = true;
            }
        }

        let platinum_unlocked = self.ensure_platinum(now_unix_secs);
        if platinum_unlocked {
            changed = true;
        }

        Some(UpdateOutcome {
            changed,
            newly_unlocked,
            platinum_unlocked,
        })
    }

    /// Unlocks slot 0 (`xbox_id = 1000`, "Vice Got a Price!") if slots `1..=54`
    /// are all unlocked and slot 0 is not yet unlocked.
    pub fn ensure_platinum(&mut self, now_unix_secs: u64) -> bool {
        if !self.entries[0].unlocked && self.entries[1..].iter().all(|e| e.unlocked) {
            self.entries[0] = AchievementProgress {
                progress: 1,
                percent: 100,
                unlocked: true,
                unlocked_at: Some(now_unix_secs),
            };
            true
        } else {
            false
        }
    }

    pub fn unlocked_count(&self) -> usize {
        self.entries.iter().filter(|e| e.unlocked).count()
    }

    pub fn earned_gamerscore(&self) -> u16 {
        self.entries
            .iter()
            .zip(ACHIEVEMENTS.iter())
            .filter(|(e, _)| e.unlocked)
            .map(|(_, meta)| meta.gamerscore)
            .sum()
    }

    pub fn to_json(&self) -> String {
        let mut out = String::from("{\n  \"version\": 1,\n  \"achievements\": [");
        let mut first = true;
        for (entry, meta) in self.entries.iter().zip(ACHIEVEMENTS.iter()) {
            if !entry.unlocked && entry.progress == 0 && entry.percent == 0 {
                continue;
            }
            if first {
                out.push('\n');
                first = false;
            } else {
                out.push_str(",\n");
            }
            let unlocked_at = match entry.unlocked_at {
                Some(ts) => ts.to_string(),
                None => String::from("null"),
            };
            let _ = write!(
                out,
                "    {{ \"xboxId\": {}, \"progress\": {}, \"percent\": {}, \"unlocked\": {}, \"unlockedAt\": {} }}",
                meta.xbox_id, entry.progress, entry.percent, entry.unlocked, unlocked_at,
            );
        }
        if !first {
            out.push_str("\n  ");
        }
        out.push_str("]\n}\n");
        out
    }

    pub fn parse_json(text: &str) -> Result<Self, String> {
        let text = text.trim_start_matches('\u{feff}').trim();
        if text.is_empty() {
            return Ok(Self::default());
        }
        let bytes = text.as_bytes();
        let mut pos = 0usize;
        let mut store = Self::default();

        skip_ws(bytes, &mut pos);
        expect_byte(bytes, &mut pos, b'{')?;
        loop {
            skip_ws(bytes, &mut pos);
            if consume_if(bytes, &mut pos, b'}') {
                break;
            }
            let key = parse_string(bytes, &mut pos)?;
            skip_ws(bytes, &mut pos);
            expect_byte(bytes, &mut pos, b':')?;
            skip_ws(bytes, &mut pos);
            if key == "achievements" {
                expect_byte(bytes, &mut pos, b'[')?;
                loop {
                    skip_ws(bytes, &mut pos);
                    if consume_if(bytes, &mut pos, b']') {
                        break;
                    }
                    parse_entry_object(bytes, &mut pos, &mut store)?;
                    skip_ws(bytes, &mut pos);
                    if consume_if(bytes, &mut pos, b',') {
                        continue;
                    }
                    expect_byte(bytes, &mut pos, b']')?;
                    break;
                }
            } else {
                skip_value(bytes, &mut pos)?;
            }
            skip_ws(bytes, &mut pos);
            if consume_if(bytes, &mut pos, b',') {
                continue;
            }
            expect_byte(bytes, &mut pos, b'}')?;
            break;
        }
        Ok(store)
    }

    pub fn load_optional(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse_json(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("reading {}: {e}", path.display())),
        }
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let parent = path
            .parent()
            .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
        fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(
            ".achievements.{}.{}.tmp",
            std::process::id(),
            seq
        ));
        let json = self.to_json();
        let write_res = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(format!("saving {}: {e}", path.display()));
        }
        Ok(())
    }
}

fn parse_entry_object(bytes: &[u8], pos: &mut usize, store: &mut AchievementStore) -> Result<(), String> {
    expect_byte(bytes, pos, b'{')?;
    let mut xbox_id: Option<u32> = None;
    let mut progress: u32 = 0;
    let mut percent: u32 = 0;
    let mut unlocked = false;
    let mut unlocked_at: Option<u64> = None;

    loop {
        skip_ws(bytes, pos);
        if consume_if(bytes, pos, b'}') {
            break;
        }
        let key = parse_string(bytes, pos)?;
        skip_ws(bytes, pos);
        expect_byte(bytes, pos, b':')?;
        skip_ws(bytes, pos);
        match key.as_str() {
            "xboxId" => xbox_id = u32::try_from(parse_u64(bytes, pos)?).ok(),
            "progress" => progress = parse_u64(bytes, pos)?.min(u64::from(u32::MAX)) as u32,
            "percent" => percent = (parse_u64(bytes, pos)?.min(100)) as u32,
            "unlocked" => unlocked = parse_bool(bytes, pos)?,
            "unlockedAt" => {
                if consume_keyword(bytes, pos, b"null") {
                    unlocked_at = None;
                } else {
                    unlocked_at = Some(parse_u64(bytes, pos)?);
                }
            }
            _ => skip_value(bytes, pos)?,
        }
        skip_ws(bytes, pos);
        if consume_if(bytes, pos, b',') {
            continue;
        }
        expect_byte(bytes, pos, b'}')?;
        break;
    }

    if let Some(id) = xbox_id
        && let Some(idx) = index_for_xbox_id(id)
    {
        let max_prog = ACHIEVEMENTS[idx].max_progress.max(1);
        if unlocked || percent >= 100 {
            store.entries[idx] = AchievementProgress {
                progress: max_prog,
                percent: 100,
                unlocked: true,
                unlocked_at,
            };
        } else {
            store.entries[idx] = AchievementProgress {
                progress: progress.min(max_prog - 1),
                percent: percent.min(99),
                unlocked: false,
                unlocked_at: None,
            };
        }
    }
    Ok(())
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn consume_if(bytes: &[u8], pos: &mut usize, expected: u8) -> bool {
    if bytes.get(*pos) == Some(&expected) {
        *pos += 1;
        true
    } else {
        false
    }
}

fn consume_keyword(bytes: &[u8], pos: &mut usize, kw: &[u8]) -> bool {
    if bytes.get(*pos..*pos + kw.len()) == Some(kw) {
        *pos += kw.len();
        true
    } else {
        false
    }
}

fn expect_byte(bytes: &[u8], pos: &mut usize, expected: u8) -> Result<(), String> {
    if consume_if(bytes, pos, expected) {
        Ok(())
    } else {
        Err(format!("expected '{}' at byte {}", expected as char, *pos))
    }
}

fn parse_string(bytes: &[u8], pos: &mut usize) -> Result<String, String> {
    expect_byte(bytes, pos, b'"')?;
    let mut out = Vec::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        *pos += 1;
        match b {
            b'"' => {
                return String::from_utf8(out)
                    .map_err(|e| format!("invalid UTF-8 string in achievements.json: {e}"));
            }
            b'\\' => {
                let Some(&esc) = bytes.get(*pos) else {
                    return Err("unterminated escape in achievements.json".into());
                };
                *pos += 1;
                out.push(match esc {
                    b'"' | b'\\' | b'/' => esc,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    other => other,
                });
            }
            other => out.push(other),
        }
    }
    Err("unterminated string in achievements.json".into())
}

fn parse_u64(bytes: &[u8], pos: &mut usize) -> Result<u64, String> {
    let start = *pos;
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        *pos += 1;
    }
    if *pos == start {
        return Err(format!("expected integer at byte {start}"));
    }
    std::str::from_utf8(&bytes[start..*pos])
        .unwrap()
        .parse::<u64>()
        .map_err(|e| format!("invalid integer at byte {start}: {e}"))
}

fn parse_bool(bytes: &[u8], pos: &mut usize) -> Result<bool, String> {
    if consume_keyword(bytes, pos, b"true") {
        Ok(true)
    } else if consume_keyword(bytes, pos, b"false") {
        Ok(false)
    } else {
        Err(format!("expected boolean at byte {}", *pos))
    }
}

fn skip_value(bytes: &[u8], pos: &mut usize) -> Result<(), String> {
    skip_ws(bytes, pos);
    let Some(&b) = bytes.get(*pos) else {
        return Err("unexpected end of achievements.json".into());
    };
    match b {
        b'"' => {
            let _ = parse_string(bytes, pos)?;
            Ok(())
        }
        b'{' => {
            *pos += 1;
            loop {
                skip_ws(bytes, pos);
                if consume_if(bytes, pos, b'}') {
                    return Ok(());
                }
                let _ = parse_string(bytes, pos)?;
                skip_ws(bytes, pos);
                expect_byte(bytes, pos, b':')?;
                skip_value(bytes, pos)?;
                skip_ws(bytes, pos);
                if consume_if(bytes, pos, b',') {
                    continue;
                }
                return expect_byte(bytes, pos, b'}');
            }
        }
        b'[' => {
            *pos += 1;
            loop {
                skip_ws(bytes, pos);
                if consume_if(bytes, pos, b']') {
                    return Ok(());
                }
                skip_value(bytes, pos)?;
                skip_ws(bytes, pos);
                if consume_if(bytes, pos, b',') {
                    continue;
                }
                return expect_byte(bytes, pos, b']');
            }
        }
        _ => {
            let start = *pos;
            while *pos < bytes.len() && !matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n' | b',' | b'}' | b']') {
                *pos += 1;
            }
            if *pos == start {
                Err(format!("unexpected token at byte {start}"))
            } else {
                Ok(())
            }
        }
    }
}

/// Pure printable-ASCII copy (`0x20..=0x7E`) for the in-game `larp-gpu` bitmap overlay font.
pub fn ascii_clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            ' ' ..= '~' => out.push(ch),
            '…' => out.push_str("..."),
            '’' | '‘' => out.push('\''),
            '“' | '”' | '„' => out.push('"'),
            '–' | '—' => out.push('-'),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_matches_binary_layout_gamerscore_tiers_and_secret_counts() {
        assert_eq!(ACHIEVEMENTS.len(), COUNT);
        let mut total_g = 0u16;
        let (mut plat, mut gold, mut silver, mut bronze) = (0usize, 0usize, 0usize, 0usize);
        let mut secret_count = 0usize;
        let mut hashes = Vec::new();

        for (i, a) in ACHIEVEMENTS.iter().enumerate() {
            assert_eq!(usize::from(a.index), i);
            if i == 0 {
                assert_eq!(a.xbox_id, 1000);
                assert_eq!(a.name_hash, 0);
                assert_eq!(a.gamerscore, 0);
            } else {
                assert_eq!(a.xbox_id, i as u32);
                assert_ne!(a.name_hash, 0);
                hashes.push(a.name_hash);
            }
            assert!(a.max_progress >= 1);
            assert!(!a.title_en.is_empty() && !a.desc_en.is_empty());
            assert!(!a.title_de.is_empty() && !a.desc_de.is_empty());
            assert!(ascii_clean(a.title_en).bytes().all(|b| (0x20..=0x7E).contains(&b)));
            assert!(ascii_clean(a.desc_en).bytes().all(|b| (0x20..=0x7E).contains(&b)));

            total_g += a.gamerscore;
            match a.tier {
                Tier::Platinum => plat += 1,
                Tier::Gold => gold += 1,
                Tier::Silver => silver += 1,
                Tier::Bronze => bronze += 1,
            }
            if a.secret {
                secret_count += 1;
            }
        }

        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), 54, "all 54 non-zero achievement hashes are unique");
        assert_eq!(total_g, TOTAL_GAMERSCORE);
        assert_eq!((plat, gold, silver, bronze), (1, 2, 6, 46));
        assert_eq!(secret_count, 28);
    }

    #[test]
    fn progress_math_matches_title_rounding_and_auto_unlocks_platinum() {
        // 249 / 250 stunts must floor to 99%, never prematurely unlocking at 100%.
        assert_eq!(compute_percent(249.0, 250.0), 99);
        assert_eq!(compute_progress(249.0, 250.0, 250, 99), 249);
        assert_eq!(compute_percent(250.0, 250.0), 100);
        assert_eq!(compute_progress(250.0, 250.0, 250, 100), 250);

        let mut store = AchievementStore::default();
        let out = store.apply_update(14, 42.0, 250.0, 250, 1000).unwrap();
        assert!(out.changed && !out.newly_unlocked && !out.platinum_unlocked);
        assert_eq!(store.entries[14].progress, 42);
        assert_eq!(store.entries[14].percent, 16);

        // Lower reported progress never regresses saved progress.
        let reg = store.apply_update(14, 10.0, 250.0, 250, 1001).unwrap();
        assert!(!reg.changed);
        assert_eq!(store.entries[14].progress, 42);

        // Unlocking 1..=53 leaves slot 0 locked; unlocking 54 auto-awards slot 0.
        for idx in 1..54 {
            let max = ACHIEVEMENTS[idx].max_progress;
            let r = store.apply_update(idx, max as f32, max as f32, max, 2000 + idx as u64).unwrap();
            assert!(r.newly_unlocked && !r.platinum_unlocked);
        }
        assert!(!store.entries[0].unlocked);
        let last = store.apply_update(54, 10.0, 10.0, 10, 3000).unwrap();
        assert!(last.newly_unlocked && last.platinum_unlocked);
        assert!(store.entries[0].unlocked);
        assert_eq!(store.entries[0].unlocked_at, Some(3000));
        assert_eq!(store.unlocked_count(), 55);
        assert_eq!(store.earned_gamerscore(), 1000);
    }

    #[test]
    fn json_round_trip_and_atomic_persistence() {
        let mut store = AchievementStore::default();
        store.apply_update(2, 1.0, 1.0, 1, 1_765_000_000).unwrap();
        store.apply_update(51, 125_000.0, 250_000.0, 250_000, 1_765_000_100).unwrap();

        let dir = std::env::temp_dir().join(format!("absinth-ach-test-{}", std::process::id()));
        let file = file_in_data_dir(&dir);
        store.save_atomic(&file).unwrap();

        let loaded = AchievementStore::load_optional(&file).unwrap();
        assert_eq!(loaded, store);
        let _ = fs::remove_dir_all(&dir);
    }
}
