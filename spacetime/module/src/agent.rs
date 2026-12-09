//! Agents: the Claude Code session that works a task, as rows of their own.
//!
//! Spec: `docs/specs/agents.allium` (step A1, task #90115):
//! `StartAgentOnFreshLaunch`, `EndAgentWhenLaunchFails`,
//! `ResumeKeepsTheAgent`, `EndAgentWhenWorktreeGoes`, `AgentsGoWithTheirTask`,
//! `BackfillCurrentAgents` and the invariants `OneCurrentAgentPerTask`,
//! `CurrentAgentTracksWorktree`, `AgentNamesAreUnique` and
//! `AgentNameIsNotAnId`. Since task #99056 also `AssignAgentOnTaskCreated`
//! (A17), the display name (A18) and `OneOpenAgentPerTask`.
//!
//! Every rule is written ONCE, generic over [`AgentStore`]: the module runs it
//! over its live tables ([`AgentTables`]) and the board's in-memory twin
//! (`src/sync/memory_caller/agents.rs`) over its own rows. The trait's methods
//! are plain row operations, so the two stores cannot disagree about a
//! decision (`spacetime-memory-store.allium: ReducerConformance`).
//!
//! Since A4 (task #90118) the live-session facts live on the agent: the window,
//! the two hook timestamps, the live-subagent count and the deferred Stop. The
//! Task row keeps their six columns, never written.

use super::*;

// -- Tables -------------------------------------------------------------------

/// One agent (`agents.allium: Agent`). Every optional column is `""` for
/// absent, never an `Option`, so a board can subscribe by it (see "Absence is
/// a sentinel, not a null" in `lib.rs`).
#[spacetimedb::table(accessor = agents)]
#[derive(Clone, Debug)]
pub struct Agent {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    /// Indexed: every task write looks up the task's current agent.
    #[index(btree)]
    pub task_id: i64,
    /// Picked by the store when the agent is assigned or starts, and never
    /// changed (A5). Unique across every agent row (A4); deleting a task frees
    /// its agents' names.
    #[unique]
    pub name: String,
    /// The machine its session runs on: the requester of the claim that
    /// started it, or the task's host for a backfilled agent. `""` while
    /// assigned. Indexed: the
    /// per-caller view serves a person the agents on the hosts they own.
    #[index(btree)]
    pub host: String,
    /// [`AGENT_START_MODES`], `""` while assigned.
    pub start_mode: String,
    /// [`AGENT_ASSIGNED`], [`AGENT_CURRENT`] or [`AGENT_ENDED`].
    pub state: String,
    /// When it launched, `""` while assigned.
    pub started_at: String,
    pub ended_at: String,
    /// [`AGENT_END_REASONS`] once ended, `""` while current.
    pub end_reason: String,
    /// The window its session runs in, `""` while paused and once ended.
    pub tmux_window: String,
    // The other five live-session columns, appended by A4. Each carries a
    // default so the store can automigrate a table that already holds rows.
    #[default("")]
    pub last_pre_tool_use_at: String,
    #[default("")]
    pub last_notification_at: String,
    #[default(0)]
    pub live_subagents: i64,
    #[default(false)]
    pub stop_pending: bool,
    #[default("")]
    pub stop_pending_at: String,
    // The background work the deferred Stop's payload listed, by kind
    // (`core.allium: BackgroundWork`, task #99124). Read only while
    // `stop_pending` holds; every defer overwrites all four.
    #[default(0)]
    pub background_shells: i64,
    #[default(0)]
    pub background_workflows: i64,
    #[default(0)]
    pub background_monitors: i64,
    #[default(0)]
    pub background_mcp_tasks: i64,
    /// `core.allium: Agent.session_busy`: the session said busy, last it
    /// reported (`agent-health.allium: HookSessionState`).
    #[default(false)]
    pub session_busy: bool,
    /// `core.allium: Agent.window_launch`: counted by [`apply_session_patch`]
    /// and the dispatch report ([`with_window`]).
    #[default(0)]
    pub window_launch: i64,
}

/// `core.allium: BackgroundWork`: one Stop payload's in-flight background
/// work, counted by kind. All zero when the payload carried no list.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackgroundWork {
    pub shells: i64,
    pub workflows: i64,
    pub monitors: i64,
    pub mcp_tasks: i64,
}

impl BackgroundWork {
    pub fn total(&self) -> i64 {
        self.shells + self.workflows + self.monitors + self.mcp_tasks
    }
}

impl Agent {
    /// The counts the deferred Stop recorded.
    pub fn background_work(&self) -> BackgroundWork {
        BackgroundWork {
            shells: self.background_shells,
            workflows: self.background_workflows,
            monitors: self.background_monitors,
            mcp_tasks: self.background_mcp_tasks,
        }
    }

    /// `this` with every count replaced by `work`'s.
    pub fn with_background_work(self, work: BackgroundWork) -> Agent {
        Agent {
            background_shells: work.shells,
            background_workflows: work.workflows,
            background_monitors: work.monitors,
            background_mcp_tasks: work.mcp_tasks,
            ..self
        }
    }

    /// `core.allium: Agent.waiting_on_background`.
    pub fn waiting_on_background(&self) -> bool {
        self.stop_pending && self.background_work().total() > 0
    }
}

/// RETIRED (`agents.allium`, A4, task #99056): the ledger that once kept every
/// agent name handed out ever. Nothing reads or writes it now; a name is held
/// while an Agent row holds it. The table stays only because SpacetimeDB
/// cannot drop a table that holds rows, and `seed_handed_out_agent_names`
/// still accepts an old snapshot's rows so an import does not fail.
#[spacetimedb::table(accessor = handed_out_agent_names, public)]
#[derive(Clone, Debug)]
pub struct HandedOutAgentName {
    #[primary_key]
    pub name: String,
    pub handed_out_at: String,
}

// -- Vocabulary ---------------------------------------------------------------

/// Picked at task creation and never launched (A17).
pub const AGENT_ASSIGNED: &str = "assigned";
pub const AGENT_CURRENT: &str = "current";
pub const AGENT_ENDED: &str = "ended";

/// The launch kinds, which are the dispatch modes (D3).
pub const AGENT_START_MODES: [&str; 3] = DISPATCH_MODES;
/// The start mode a backfilled agent gets: the store cannot tell how the old
/// session started, and dispatch is the common case.
pub const AGENT_BACKFILL_START_MODE: &str = "dispatch";

pub const AGENT_END_REPLACED: &str = "replaced";
pub const AGENT_END_WORKTREE_GONE: &str = "worktree_gone";
pub const AGENT_END_LAUNCH_FAILED: &str = "launch_failed";
pub const AGENT_END_REASONS: [&str; 3] = [
    AGENT_END_REPLACED,
    AGENT_END_WORKTREE_GONE,
    AGENT_END_LAUNCH_FAILED,
];

/// The first names an agent's name is drawn from (`agents.allium`, decision
/// A11). Three to seven lowercase letters each, none a common English word or
/// a tool name. Append-only in spirit: a stored
/// name is never recomputed, so editing the list changes only names not yet
/// handed out.
pub const AGENT_NAMES: &[&str] = &[
    "ada", "linus", "grace", "alan", "edsger", "barbara", "donald", "dennis", "bjarne", "guido",
    "larry", "niklaus", "tony", "frances", "radia", "hedy", "dorothy", "annie", "aaron", "abel",
    "abby", "adele", "adrian", "agnes", "ahmed", "aida", "aiko", "aisha", "akira", "alba",
    "albert", "aldo", "alec", "alex", "alfie", "alice", "alina", "alma", "alvaro", "amara",
    "amelia", "amir", "amos", "ana", "anders", "andrea", "andrei", "angela", "anika", "anita",
    "anja", "anna", "anton", "anya", "arjun", "arlo", "arne", "arturo", "asha", "astrid", "axel",
    "ayla", "aziz", "babak", "beata", "bella", "benji", "berit", "bianca", "bjorn", "blair",
    "boris", "brenda", "bruno", "caleb", "camila", "carla", "carlos", "carmen", "cecil", "celia",
    "cesar", "chiara", "chloe", "clara", "colin", "conor", "cora", "cyrus", "dafne", "dalia",
    "damian", "dana", "daniel", "dante", "daria", "darius", "david", "dina", "diego", "dimitri",
    "dora", "dmitri", "duncan", "edgar", "edith", "edwin", "eileen", "elena", "elias", "elif",
    "eliza", "ella", "elsa", "elton", "emil", "emma", "enzo", "erik", "erika", "ernst", "esme",
    "esther", "ethan", "eva", "evan", "ezra", "fabio", "farah", "fatima", "felix", "fiona",
    "floyd", "freya", "frida", "fumiko", "gabe", "gaia", "gemma", "georg", "gerda", "gina",
    "gideon", "gilda", "giulia", "goran", "greta", "gunnar", "gustav", "hakim", "hana", "hannah",
    "hans", "harold", "harvey", "helen", "helga", "henrik", "herman", "hilda", "hiro", "hugh",
    "ibrahim", "igor", "ilse", "imani", "imogen", "ines", "inga", "ingrid", "irene", "isaac",
    "isla", "ismail", "ivan", "jakob", "jamal", "janet", "janis", "jasmin", "javier", "jens",
    "jesper", "joan", "joel", "johan", "jonas", "jorge", "josef", "joyce", "juan", "jude", "jules",
    "juno", "kamal", "kamila", "karim", "karin", "karl", "kasper", "kate", "katja", "keiko",
    "kenji", "kevin", "khalid", "kira", "klaus", "kofi", "kurt", "lara", "lars", "laura", "leah",
    "leif", "lena", "leon", "leona", "liam", "lina", "linnea", "lionel", "lisa", "liv", "lorenzo",
    "lotte", "louis", "luca", "lucia", "lucy", "ludwig", "luis", "luka", "luna", "magnus", "maja",
    "malik", "mara", "marco", "marcus", "maria", "marie", "mario", "marta", "martin", "mateo",
    "matilda", "maud", "mehmet", "mila", "milan", "milo", "mina", "miriam", "moira", "monika",
    "morten", "mustafa", "nadia", "nadine", "naomi", "nasir", "natalia", "nathan", "neha", "nico",
    "nils", "nina", "noah", "nora", "nour", "odile", "olaf", "olga", "oliver", "omar", "oona",
    "orla", "otis", "otto", "owen", "pablo", "paloma", "paolo", "pavel", "pedro", "petra",
    "philip", "pia", "pietro", "priya", "quentin", "quinn", "rafael", "rahul", "rania", "raoul",
    "ravi", "rebecca", "reza", "rhea", "rina", "rita", "roberto", "rohan", "rosa", "ryan",
    "sabine", "sadie", "sakura", "salma", "samir", "sana", "sara", "sasha", "selma", "sergei",
    "shira", "silas", "silvia", "simon", "sina", "sofia", "sonja", "soren", "stefan", "stella",
    "sven", "tamara", "tanya", "tara", "teresa", "theo", "thea", "thomas", "tilda", "timo",
    "tobias", "tomas", "tove", "tristan", "tuva", "ulla", "ulrich", "ursula", "valeria", "vera",
    "viggo", "vilma", "vincent", "vivian", "walter", "wanda", "wendy", "wilma", "xavier", "ximena",
    "yara", "yasmin", "yusuf", "yuki", "yuri", "yvonne", "zainab", "zara", "zeke", "zeynep", "zoe",
    "zola", "zora", "agata", "ahmad", "alain", "alfred", "amina", "andre", "anke", "ansel",
    "ariel", "arvid", "atticus", "beatriz", "benny", "bernd", "boaz", "brigid", "bram", "carina",
    "cato", "cedric", "cillian", "clemens", "cosima", "dagny", "dario", "dolores", "ebba", "edda",
    "egon", "eino", "elio", "elke", "elmer", "elvira", "emeric", "enya", "erno", "esa", "fenna",
    "filip", "finn", "flavia", "folke", "fred", "gaspar", "gerrit", "gisela", "gwen", "hadley",
    "halima", "hamid", "hedda", "heidi", "hiroshi", "holger", "horace", "ilona", "ilya", "inez",
    "ingo", "irma", "isidor", "ivar", "janne", "jaro", "jelena", "jiro", "joakim", "jorah",
    "jovan", "kalle", "kamran", "karla", "katrin", "kazuo", "kiran", "knut", "kristof", "laila",
    "lamar", "lasse", "leila", "lemar", "leopold", "levi", "lidia", "lorna", "lydia", "mads",
    "maeve", "malin", "manon", "marek", "mariko", "marit", "matteo", "matti", "meera", "mikael",
    "miko", "mira", "mirko", "nanna", "nasser", "neil", "nella", "nestor", "nika", "nikita",
    "nikola", "nuno", "octavia", "olivia", "ondrej", "oriol", "oskar", "paavo", "patrik", "paula",
    "petter", "piotr", "rafa", "ragnar", "ramon", "ranya", "rasmus", "raul", "renata", "rolf",
    "ronja", "salim", "saskia", "selin", "seren", "signe", "siri", "sixten", "stig", "sune",
    "svea", "taavi", "tahir", "tekla", "tereza", "thilo", "tiago", "toivo", "torben", "valter",
    "vanja", "vesna", "vidar", "vilhelm", "wiebke", "wilhelm", "yannick", "yoshi", "zaid", "zelda",
    "zenon", "zlata", "zuri", "ayo", "chidi", "chika", "dayo", "ebele", "emeka", "femi", "ifeoma",
    "kwame", "kwasi", "nkechi", "segun", "tunde", "zuberi", "akiko", "ayumi", "daiki", "haruki",
    "hideo", "isamu", "kaito", "kaori", "kazu", "kenta", "naoki", "riko", "satoshi", "sora",
    "takumi", "yoko", "yuko", "yumi", "deepa", "devi", "gita", "hari", "indira", "kavya",
    "lakshmi", "meena", "mohan", "nikhil", "padma", "rajesh", "sanjay", "sita", "sunil", "tanvi",
    "usha", "vikram", "chen", "jian", "ning", "qing", "rui", "shu", "wei", "xin", "ying", "yong",
    "zhen", "binh", "hoa", "khanh", "linh", "minh", "ngoc", "phuong", "quang", "thanh", "tuan",
    "ahn", "eun", "hyun", "jisoo", "minji", "yoon", "aleksi", "aino", "eero", "ilkka", "juha",
    "kaisa", "kalevi", "lauri", "leena", "mikko", "paivi", "riikka", "sanna", "seppo", "tuomas",
    "ville", "bogdan", "dusan", "ivana", "jasna", "lazar", "milos", "nevena", "ognjen", "radovan",
    "sanja", "vlado", "zoran",
    "aarav", "abdul", "abebe", "abena", "abril", "achim", "adaeze", "adel", "adina", "adnan",
    "adolfo", "afonso", "agnar", "agneta", "aharon", "ahti", "aidan", "aileen", "ailsa", "aimee",
    "ainhoa", "ainsley", "aitor", "ajay", "akash", "akosua", "alana", "alberto", "alda", "aldous",
    "aleida", "alejo", "aleks", "alessia", "alexei", "alfredo", "ali", "alicia", "alida", "alisa",
    "alister", "alonso", "alva", "alvin", "amalia", "amanda", "amaya", "amelie", "amira", "anahi",
    "anais", "anand", "andile", "andras", "andrej", "andres", "andy", "aneta", "anisa", "annika",
    "ansgar", "anselm", "antje", "antoine", "antonia", "anwar", "aoife", "arash", "ardit", "ari",
    "arianna", "arik", "arin", "arkady", "armand", "armin", "arnav", "aron", "arun", "arya", "asa",
    "asger", "ashok", "aslan", "asmund", "assia", "ata", "ataahua", "audra", "audun", "avery",
    "avi", "avner", "axelle", "ayaan", "ayana", "ayden", "aysel", "azadeh", "azra", "babette",
    "bakari", "balazs", "baldur", "baran", "barack", "beatrix", "belen", "benedek", "benoit",
    "bente", "berta", "bertil", "bettina", "bilal", "birgit", "birte", "bodil", "bohdan", "bolat",
    "borja", "bosko", "branka", "brendan", "bruna", "bryce", "burak", "caio", "camille", "carin",
    "carola", "caspar", "catrin", "cecilia", "cemal", "chandra", "chanel", "chantal", "chiaki",
    "chinedu", "chioma", "cian", "ciara", "cirilo", "clea", "colette", "conrad", "corinna",
    "cormac", "cosmin", "csaba", "cyril", "dagmar", "daisuke", "damla", "dani", "danica", "danila",
    "darko", "dawit", "declan", "deniz", "denise", "derek", "desmond", "devin", "dhruv", "didier",
    "dilan", "dilnoza", "dinah", "dominik", "donal", "dorota", "dragan", "dunja", "eamon", "edin",
    "edmund", "eduardo", "efrat", "efua", "egil", "eija", "eivind", "eldar", "eleni", "eliana",
    "elin", "elisa", "elmira", "eloise", "elvin", "emanuel", "emilia", "emre", "ena", "endre",
    "enrico", "enrique", "ernesto", "esben", "esko", "estela", "estelle", "esteban", "etienne",
    "eugen", "evelina", "evren", "ewa", "ewan", "fadi", "faisal", "fannar", "farid", "farouk",
    "fausto", "felipe", "ferran", "filippa", "finlay", "florian", "fotini", "fridolf", "frode",
    "fulvia", "gabor", "galina", "gaston", "gaurav", "gavin", "gebre", "gennaro", "gergo",
    "gerhard", "gianni", "gil", "gilles", "ginevra", "giorgio", "giselle", "gitte", "gizem",
    "gordon", "gulnara", "gunilla", "gustavo", "habib", "hadi", "hafsa", "hagen", "haim", "haldor",
    "halvard", "hannes", "harald", "haris", "haruka", "hasse", "hassan", "hatice", "heike", "heinz",
    "heli", "helmut", "henning", "hilde", "hinata", "hiroko", "hubert", "huong", "hussein", "iain",
    "ian", "ibon", "ida", "idris", "ignacio", "ilan", "ilaria", "ilkay", "imre", "inaki", "inas",
    "ingvar", "ioana", "iosif", "irina", "irja", "isak", "isobel", "istvan", "itzel", "ivo",
    "iwona", "izumi", "jacinta", "jaime", "jalil", "jana", "janek", "janika", "janos", "jarek",
    "javad", "jenni", "jeroen", "jimena", "joachim", "joanna", "joao", "jocelyn", "jodie",
    "johanna", "jolanta", "jordi", "jorg", "josefa", "jovana", "judit", "juliana", "julien",
    "jurgen", "justus", "jutta", "kaan", "kadir", "kalina", "kaoru", "kareem", "kari", "karina",
    "karsten", "kasia", "katalin", "kaya", "kees", "keira", "kemal", "kerstin", "khadija", "kian",
    "kieran", "kilian", "kimiko", "kinga", "kirsten", "kjell", "klara", "kodai", "kojo", "kolya",
    "konrad", "kostas", "kumar", "kunal", "kyra", "lajos", "lanna", "laszlo", "laurent", "lavinia",
    "lazaro", "leandro", "leela", "lennart", "leonie", "leonora", "leticia", "letizia", "liesel",
    "lili", "lilja", "lisbeth", "liu", "lize", "lorenz", "loretta", "lorin", "lotta", "lourdes",
    "luana", "lucas", "luciana", "ludmila", "lukas", "lumi", "lutz", "maarten", "mabel", "madhu",
    "mahmoud", "mai", "maira", "malak", "malte", "mamadou", "manfred", "manish", "manuel",
    "marcela", "margit", "mariam", "marija", "marisol", "marius", "marjan", "markus", "marlene",
    "matias", "maura", "mehdi", "mei", "meital", "melina", "merete", "meryem", "michal", "miguel",
    "mihai", "mika", "mikel", "miyu", "mohamed", "moritz", "muriel", "myriam", "nadav", "nahla",
    "nair", "nanami", "nando", "narges", "nasrin", "natasha", "naveen", "nazira", "neema", "nele",
    "nesrin", "niamh", "nicola", "nicolas", "niels", "nikolai", "nilufar", "nima", "nisha", "noam",
    "noemi", "norbert", "nuria", "nyla", "ofelia", "oksana", "oleg", "olek", "oliwia", "olli",
    "omari", "onur", "orhan", "orsolya", "osman", "oswald", "ottilie", "oyvind", "ozlem", "paola",
    "paulo", "pavla", "pawel", "pekka", "perla", "petr", "pirjo", "ponni", "preben", "qadir",
    "qasim", "quilla", "rachel", "radu", "rafal", "rahim", "raija", "raimo", "raisa", "rajiv",
    "ramona", "randa", "ranjit", "rashid", "ravn", "rebeka", "remi", "rene", "ricardo", "rickard",
    "rieke", "rikard", "rinat", "riya", "roald", "rocio", "rodrigo", "roisin", "romy", "ronan",
    "roxana", "ruben", "rudolf", "rumi", "saad", "sabri", "sacha", "safiya", "sahil", "saija",
    "samira", "sandor", "sardor", "seda", "selim", "sergio", "severin", "shahid", "shai", "shiloh",
    "shirin", "shlomo", "sigrid", "silja", "silke", "simona", "sinead", "sirkka", "siobhan",
    "solveig", "sonia", "stellan", "stina", "sumiko", "susanna", "suvi", "tadeusz", "taisto",
    "takeshi", "talia", "tamar", "tanja", "tarik", "tasha", "tatiana", "tavita", "teodor", "teun",
    "thabo", "theresa", "thijs", "tiina", "timur", "tina", "titus", "tobit", "tomasz", "tommi",
    "tonje", "torvald", "tova", "tuomo", "tyra", "ugo", "ulf", "ulrika", "uma", "umar", "une",
    "urs", "vaclav", "vadim", "valdis", "vasil", "vasco", "veikko", "velma", "venla", "vesa",
    "vicente", "vida", "viktor", "vilja", "vilmos", "vito", "vivek", "vlasta", "vojtech", "wahid",
    "waleed", "walid", "wanjiru", "wenche", "werner", "wilfred", "willem", "winona", "yael", "yago",
    "yahya", "yannis", "yasir", "yasuo", "yelena", "yesenia", "yevgeny", "yitzhak", "yngve",
    "yosef", "yrsa", "yuka", "yusra", "yves", "zahra", "zakaria", "zaneta", "zarina", "zdenek",
    "zeno", "zita", "zofia", "zoltan", "zubair", "zuzana", "abiola", "adaora", "adebayo", "adwoa",
    "afia", "akua", "amadi", "amare", "ayodele", "bisi", "chinwe", "chukwu", "ekow", "esi",
    "folake", "funmi", "gyasi", "jabari", "kagiso", "kamau", "kayode", "kehinde", "kwabena",
    "lerato", "lindiwe", "makena", "mandla", "mbali", "mosi", "nala", "nia", "njeri", "nomsa",
    "olu", "oluchi", "palesa", "rudo", "sefu", "sipho", "tendai", "themba", "uzoma", "wambui",
    "zodwa", "aiyana", "akemi", "asuka", "atsuko", "ayame", "chie", "emiko", "eiji", "fuyuko",
    "goro", "hanae", "haruto", "hikaru", "hisako", "hotaru", "isao", "itsuki", "junko", "kanako",
    "katsu", "kiyoshi", "koji", "kumiko", "mamoru", "masaru", "michiko", "minoru", "misaki",
    "mitsuo", "momoko", "natsuki", "noboru", "noriko", "osamu", "reiko", "ryo", "ryota", "saburo",
    "sachiko", "sayuri", "shiori", "shota", "sumire", "tadashi", "tomoko", "toshi", "yasu", "yuina",
    "yuto", "aditi", "aman", "amitabh", "anjali", "bhavna", "chetan", "darsh", "dilip", "gauri",
    "gopal", "harsha", "ishaan", "jaya", "kabir", "lalit", "madhav", "mahesh", "manoj", "neel",
    "nitin", "pooja", "pranav", "rajan", "rakesh", "ritu", "rohit", "sameer", "sarita", "shalini",
    "shreya", "suresh", "swati", "tarun", "uday", "varun", "vijay", "vinod", "yamini", "bao",
    "feng", "hua", "jie", "qiang", "xia", "xue", "yun", "zhao", "zhi", "anh", "bich", "cuong",
    "giang", "hai", "hanh", "huy", "phong", "thao", "thu", "trang", "trung", "vinh", "chae", "chul",
    "eunji", "haneul", "jae", "jihoon", "jimin", "jiwoo", "kyung", "minho", "seojun", "seung",
    "taeyang", "woojin", "yeon", "aki", "elina", "hannu", "heikki", "jaana", "jari", "joonas",
    "jukka", "kaarlo", "kerttu", "lassi", "maija", "marjo", "niilo", "onni", "outi", "pentti",
    "raili", "reijo", "saara", "sakari", "sulo", "taina", "tapio", "terhi", "toni", "veli", "anka",
    "bojan", "danijel", "dragana", "ilija", "jovanka", "ljuba", "marko", "milena", "nemanja",
    "petar", "sava", "slavko", "tijana", "vuk", "zarko", "alfhild", "arnfinn", "asbjorn", "birger",
    "dagfinn", "eskil", "frej", "gisli", "hakon", "halla", "hjalmar", "ingolf", "jorunn", "leiv",
    "njal", "ragna", "sigrun", "snorri", "sverre", "thyra", "ulv", "unni", "valborg", "yngvild",
    "aart", "anouk", "daan", "femke", "geert", "hanneke", "jelle", "joost", "koen", "lieke", "luuk",
    "maartje", "niek", "roos", "sietske", "stijn", "tess", "wout", "bodo", "detlef", "erwin",
    "hanno", "hartmut", "heiko", "jochen", "lothar", "margot", "ottmar", "volker", "wiltrud",
    "bastien", "damien", "elodie", "fabien", "gaelle", "gaspard", "loic", "mathis", "maelle",
    "noemie", "oceane", "romain", "solene", "yann", "alessio", "beppe", "carmela", "donato",
    "ilario", "lorella", "ornella", "piero", "rocco", "sabrina", "tiziana", "agustin", "anselmo",
    "benito", "emilio", "fermin", "jacinto", "reyes", "soledad", "teodoro", "ximo", "bento",
    "caetano", "diogo", "duarte", "filipa", "joaquim", "leonor", "bartosz", "bozena", "czeslaw",
    "grazyna", "halina", "jadwiga", "janusz", "maciej", "mieczys", "radek", "tomek", "urszula",
    "zosia", "anezka", "bohumil", "dalibor", "jarmila", "jiri", "libuse", "lubos", "milada",
    "premysl", "radka", "vaclava", "zdenka", "aniko", "boglar", "csilla", "gyorgy", "ildiko",
    "jozsef", "kata", "lorinc", "orsi", "szilvia", "tibor", "zsofia", "zsolt", "akos", "aurel",
    "bogdana", "ileana", "iulia", "liviu", "mircea", "nicu", "oana", "petru", "sorin", "vasile",
    "viorica", "anatoly", "dasha", "fedor", "galya", "grigory", "ilyusha", "kirill", "larisa",
    "misha", "nadya", "pyotr", "rodion", "timofey", "vasily", "yulia", "zhenya", "arman", "arsen",
    "artur", "gohar", "hasmik", "lilit", "narek", "tigran", "vardan", "ayten", "elchin", "gunel",
    "leyla", "nigar", "rashad", "sevda", "tural", "anel", "aibek", "aigul", "aizhan", "dauren",
    "erlan", "nurlan", "saule", "zhanna", "alev", "aylin", "cansu", "cem", "ece", "emine", "eylul",
    "gonca", "hakan", "irem", "kerem", "levent", "melek", "mert", "oya", "sinan", "tolga", "yigit",
    "ahmet", "aydin", "ayse", "bulent", "cengiz", "demir", "esra", "fatih", "ferhat", "huseyin",
    "kenan", "murat", "nihal", "ozan", "sevgi", "umut", "yasemin", "ehsan", "farhad", "golnar",
    "hamed", "kaveh", "laleh", "mahsa", "maryam", "nasim", "omid", "parisa", "roya", "sahar",
    "vahid", "yasaman", "ayman", "bashir", "ghada", "hiba", "issa", "jamila", "khalil", "majid",
    "nabil", "samer", "tarek", "youssef", "dov", "efraim", "eitan", "galit", "gilad", "hadas",
    "ilana", "liora", "meir", "nir", "ofer", "reuven", "ronit", "shimon", "zev", "ariana", "cielo",
    "damaris", "elba", "hilario", "lucio", "marisa", "nayeli", "octavio", "paz", "renzo", "sabas",
    "tadeo", "uxia", "zaira", "akoni", "iolana", "kalani", "keala", "keanu", "leilani", "mahina",
    "makoa", "noelani", "aroha", "hemi", "manaia", "rangi", "tama", "wiremu", "arnaud", "evrard",
    "fanchon", "gautier", "helene", "lucien", "odette", "renaud", "sylvain", "thierry", "aada",
    "aamu", "aapo", "abdi", "adeola", "adeline", "agathe", "aglae", "ahiga", "aiden", "ailbhe",
    "ainara", "aksel", "aldona", "alesha", "alfreda", "algot", "alinta", "almira", "alois", "alrik",
    "altan", "amadeo", "amalie", "amaru", "amedeo", "amilia", "anahit", "anatol", "aneira",
    "angelo", "anissa", "annette", "annukka", "anouar", "antero", "antti", "anuli", "aral", "arda",
    "ardian", "arielle", "arnulf", "arseni", "arvi", "asko", "aslaug", "asmo", "astra", "atsushi",
    "audrius", "auke", "aurelio", "ausra", "avelina", "aviva", "ayaka", "aziza", "baldwin",
    "bartek", "bea", "bekir", "bendik", "bengt", "benno", "berthe", "betul", "bettan", "biljana",
    "birkir", "bjarni", "blanka", "bodvar", "boel", "bolek", "branko", "brynja", "burcu", "caelan",
    "cahir", "cameron", "carmelo", "caro", "casimir", "cecile", "cedrik", "celina", "cenk", "chaim",
    "charis", "chiyo", "cilla", "cinzia", "ciril", "cleo", "corina", "cuno", "dagrun", "dalila",
    "danuta", "darina", "darja", "davor", "delia", "demian", "denis", "devika", "didrik", "dilek",
    "dimitra", "dinara", "dmitrij", "dominga", "dorte", "dragica", "durga", "dzhamil", "eddie",
    "edita", "eetu", "efe", "efrem", "egle", "eilis", "eirik", "ekin", "elia", "elida", "ellinor",
    "elsie", "emina", "emmi", "enar", "engla", "enno", "ercan", "erdem", "erlend", "ernesta",
    "estrid", "eszter", "eufemia", "evgeni", "evy", "fabiana", "fahad", "faiza", "fanni", "farzana",
    "fausta", "felicia", "fenja", "ferdi", "filiz", "finja", "fintan", "folkert", "franka",
    "frauke", "fredrik", "freja", "fritjof", "fumie", "gaukur", "gavril", "gert", "gianna",
    "godfrey", "golda", "grazia", "gudny", "guiomar", "gulsen", "gunvor", "gustaf", "hajime",
    "hakima", "halldor", "hallie", "hamish", "hanako", "hania", "hanne", "harun", "hayden",
    "hedvig", "heino", "helle", "helvi", "hennie", "henri", "herta", "hidde", "hiltrud", "hjordis",
    "hoda", "honora", "hrafn", "huldah", "hulya", "ibbe", "idun", "igone", "imke", "inari", "indra",
    "inessa", "ingmar", "ioanna", "ireneo", "irmgard", "isa", "iselin", "isko", "ivanka", "iveta",
    "jaakko", "jaan", "jacques", "jagoda", "jakub", "jalmari", "janina", "jannik", "jarle", "jarno",
    "jette", "jirka", "joelle", "jokke", "jolene", "jonne", "jori", "jorinde", "jostein", "jovita",
    "judita", "jurij", "jussi", "kaija", "kaja", "kamilla", "kaoruko", "karel", "karita", "kasimir",
    "kaspar", "katri", "katsumi", "kazimir", "keijo", "kelda", "kenzo", "kiara", "kimi", "kirsi",
    "kjersti", "klemen", "kolja", "koray", "kristin", "kustaa", "laia", "larissa", "laurits",
    "lauritz", "leanne", "lejla", "lennox", "leni", "letitia", "liisa", "lilian", "lilo", "liudas",
    "ludovic", "lyubov", "madis", "madlen", "maelys", "maiken", "makoto", "malena", "malva",
    "manja", "mareike", "mariela", "marika", "marjut", "marketa", "marlies", "marthe", "matej",
    "melinda", "melker", "meret", "merja", "mette", "miia", "mikaela", "milda", "mileva", "mirja",
    "mirela", "mojca", "monja", "munir", "naim", "nanette", "narve", "natalie", "nedim", "nicolai",
    "nienke", "nikolaj", "nilda", "ninni", "nirmala", "noora", "nouria", "nurul", "oddny", "odilia",
    "ofra", "olavi", "oldrich", "olivier", "olof", "orsola", "osvaldo", "otso", "ottavio", "paivo",
    "paju", "pamela", "paquita", "pauli", "peder", "petrus", "pihla", "pirkko", "priit", "raimund",
    "rakel", "ralf", "randi", "raquel", "rauha", "rebekka", "regine", "reidar", "reino", "reka",
    "rigmor", "rikke", "rimma", "risto", "rodica", "rolanda", "rosalie", "rosine", "rozalia",
    "runa", "rutger", "ruta", "ryszard", "sabah", "salla", "santeri", "sanne", "sanni", "sarai",
    "savina", "sebbe", "selda", "selja", "senja", "sesilie", "seija", "severi", "siddhi", "sigve",
    "silvio", "simen", "sindre", "sirje", "sivert", "sjoerd", "slavka", "snezana", "sofie", "solvi",
    "sondre", "stasia", "stelian", "sture", "suleika", "sulev", "sunniva", "svante", "sylwia",
    "tahvo", "taija", "tamsin", "tanel", "tapani", "tarja", "teemu", "terje", "tessa", "thyge",
    "tiia", "tilman", "timea", "tirza", "tjark", "toini", "tomoki", "toril", "torunn", "tuija",
    "tuuli", "tyko", "ugne", "ulrik", "unna", "urho", "urmas", "ursel", "uschi", "vaida", "valery",
    "valto", "varpu", "veera", "vello", "vendela", "vergil", "verner", "vibeke", "vieno", "vigdis",
    "vilho", "vladan", "wendel", "wibke", "wido", "wiola", "xiomara", "yana", "yasna", "yelda",
    "yildiz", "yoel", "yohan", "yolanda", "yonca", "yrjo", "yusuke", "zaina", "zakir", "zbyszek",
    "zdravko", "zehra", "zelia", "zeljko", "zeynel", "zinaida", "zivan", "zlatko", "zorica",
];

// -- Pure rules ---------------------------------------------------------------

/// Pick a name no agent row holds: the shared walk over [`AGENT_NAMES`], with
/// the numbered fallback once every name is taken (A4).
pub fn pick_agent_name(seed: u64, is_taken: impl Fn(&str) -> bool) -> String {
    pick_word(AGENT_NAMES, seed, is_taken)
}

/// `Agent.created(...)` as every rule that starts one writes it.
pub fn new_agent(task_id: i64, name: &str, host: &str, start_mode: &str, now: &str) -> Agent {
    Agent {
        task_id,
        name: name.into(),
        host: host.into(),
        start_mode: start_mode.into(),
        state: AGENT_CURRENT.into(),
        started_at: now.into(),
        ..blank_agent()
    }
}

/// What ending an agent writes (`EndedAgentHoldsNothing`): the state, the
/// stamp, the reason, and no window, no subagents and no pending Stop. The
/// hook timestamps stay, as history nothing reads.
pub fn ended_agent(agent: Agent, reason: &str, now: &str) -> Agent {
    Agent {
        state: AGENT_ENDED.into(),
        ended_at: now.into(),
        end_reason: reason.into(),
        tmux_window: String::new(),
        live_subagents: 0,
        stop_pending: false,
        ..agent
    }
}

/// Whether `agent` holds any of the six session facts. An assigned agent
/// holds none (`AssignedAgentHasNoSession`).
pub fn agent_holds_session_facts(agent: &Agent) -> bool {
    !agent.tmux_window.is_empty()
        || !agent.last_pre_tool_use_at.is_empty()
        || !agent.last_notification_at.is_empty()
        || agent.live_subagents != 0
        || agent.stop_pending
        || !agent.stop_pending_at.is_empty()
}

/// Whether `task` still carries any of the six session facts A4 moved off it:
/// a row from a store published before A4, or an old snapshot.
pub fn task_holds_session_facts(task: &Task) -> bool {
    !task.tmux_window.is_empty()
        || !task.last_pre_tool_use_at.is_empty()
        || !task.last_notification_at.is_empty()
        || task.live_subagents != 0
        || task.stop_pending
        || !task.stop_pending_at.is_empty()
}

/// `task` with the six session facts blanked: what the Task row holds since A4.
pub fn without_session_facts(task: Task) -> Task {
    Task {
        tmux_window: String::new(),
        last_pre_tool_use_at: String::new(),
        last_notification_at: String::new(),
        live_subagents: 0,
        stop_pending: false,
        stop_pending_at: String::new(),
        ..task
    }
}

/// Whether a patch names any of the six session facts.
pub fn patch_names_session_facts(patch: &TaskPatch) -> bool {
    patch.tmux_window.is_some()
        || patch.last_pre_tool_use_at.is_some()
        || patch.last_notification_at.is_some()
        || patch.live_subagents.is_some()
        || patch.stop_pending.is_some()
        || patch.stop_pending_at.is_some()
}

/// A patch that RELEASES the current agent's tmux window (names an empty one
/// while the agent holds one) is the detach's row write, so it needs the same
/// host check as the draining clear: only the owner of the task's host may
/// make it (`split-pane.allium: DetachTmux`). Releasing a window nobody
/// holds is a no-op and is not judged.
pub fn check_window_release(
    window_held: bool,
    task_host: &str,
    host: Option<&Host>,
    caller: &str,
    patch: &TaskPatch,
) -> Result<(), String> {
    let releases = window_held && patch.tmux_window.as_deref() == Some("");
    if !releases {
        return Ok(());
    }
    validate_task_host_acting_for(task_host, host, caller)
}

/// A patch that SETS a session fact for a task with no current agent has
/// nowhere to put it, and is refused. One that only clears (a blank, a zero,
/// `false`) is a no-op, as clearing what is not there always is
/// (`agents.allium`, decision A15).
pub fn check_session_patch(has_current_agent: bool, patch: &TaskPatch) -> Result<(), String> {
    let sets = patch.tmux_window.as_deref().is_some_and(|v| !v.is_empty())
        || patch
            .last_pre_tool_use_at
            .as_deref()
            .is_some_and(|v| !v.is_empty())
        || patch
            .last_notification_at
            .as_deref()
            .is_some_and(|v| !v.is_empty())
        || patch.live_subagents.is_some_and(|v| v != 0)
        || patch.stop_pending == Some(true)
        || patch
            .stop_pending_at
            .as_deref()
            .is_some_and(|v| !v.is_empty());
    if sets && !has_current_agent {
        return Err("the task has no current agent to hold the session fact".into());
    }
    Ok(())
}

/// The window of `task_id`'s current agent, `""` when it has none or the
/// agent holds no window (`core.allium: Task.current_window`).
pub fn session_window<S: AgentStore + ?Sized>(store: &S, task_id: i64) -> String {
    current_agent(store, task_id)
        .map(|a| a.tmux_window)
        .unwrap_or_default()
}

/// `session_window` over [`StoreReads`], for a check that reads before it
/// writes.
pub fn current_window(r: &impl StoreReads, task_id: i64) -> String {
    r.agents_of(task_id)
        .into_iter()
        .find(|a| a.state == AGENT_CURRENT)
        .map(|a| a.tmux_window)
        .unwrap_or_default()
}

/// What a close writes to the task's current agent: the window cleared, and a
/// deferred Stop with it (both leave running).
pub fn close_agent_session<S: AgentStore + ?Sized>(store: &mut S, task_id: i64) {
    update_current_agent(store, task_id, |agent| Agent {
        tmux_window: String::new(),
        stop_pending: false,
        ..agent
    });
}

/// Apply the session half of a patch to the agent that holds it.
/// `enters_running` is whether the same write moves the task into running.
pub fn apply_session_patch(agent: Agent, patch: &TaskPatch, enters_running: bool) -> Agent {
    let launches = patch
        .tmux_window
        .as_deref()
        .is_some_and(|w| !w.is_empty() && (enters_running || w != agent.tmux_window));
    Agent {
        window_launch: agent.window_launch + i64::from(launches),
        tmux_window: patch.tmux_window.clone().unwrap_or(agent.tmux_window),
        last_pre_tool_use_at: patch
            .last_pre_tool_use_at
            .clone()
            .unwrap_or(agent.last_pre_tool_use_at),
        last_notification_at: patch
            .last_notification_at
            .clone()
            .unwrap_or(agent.last_notification_at),
        live_subagents: patch.live_subagents.unwrap_or(agent.live_subagents),
        stop_pending: patch.stop_pending.unwrap_or(agent.stop_pending),
        stop_pending_at: patch
            .stop_pending_at
            .clone()
            .unwrap_or(agent.stop_pending_at),
        ..agent
    }
}

/// `agent` given `window`: one launch more (`core.allium: Agent.window_launch`).
pub fn with_window(agent: Agent, window: &str) -> Agent {
    Agent {
        tmux_window: window.into(),
        window_launch: agent.window_launch + 1,
        ..agent
    }
}

/// `agent` carrying the session facts `task` still holds (the backfill).
pub fn with_session_facts_of(agent: Agent, task: &Task) -> Agent {
    Agent {
        tmux_window: task.tmux_window.clone(),
        last_pre_tool_use_at: task.last_pre_tool_use_at.clone(),
        last_notification_at: task.last_notification_at.clone(),
        live_subagents: task.live_subagents,
        stop_pending: task.stop_pending,
        stop_pending_at: task.stop_pending_at.clone(),
        ..agent
    }
}

/// What a task write owes the task's current agent.
#[derive(Debug, PartialEq, Eq)]
pub enum AgentFollowUp {
    /// Nothing changed that an agent follows.
    Nothing,
    /// The worktree was cleared: end the agent (`EndAgentWhenWorktreeGoes`).
    End,
}

/// Decide [`AgentFollowUp`] for a write of `row` over `prior` (`None` for a
/// new task, which has no agent yet).
pub fn agent_follow_up(prior: Option<&Task>, row: &Task) -> AgentFollowUp {
    let Some(prior) = prior else {
        return AgentFollowUp::Nothing;
    };
    if !prior.worktree.is_empty() && row.worktree.is_empty() {
        AgentFollowUp::End
    } else {
        AgentFollowUp::Nothing
    }
}

/// The row-local agent invariants a seeded row must keep (`seed_agents`):
/// a known vocabulary, `AgentNameIsNotAnId`, `EndedAgentHoldsNothing`, and an
/// end reason exactly when the agent has ended.
pub fn validate_seeded_agent(row: &Agent) -> Result<(), String> {
    let id = row.id;
    // AgentNameIsNotAnId, by the format rule every picked name already passes.
    validate_agent_name(&row.name).map_err(|why| format!("agent {id}: {why}"))?;
    let ended = match row.state.as_str() {
        AGENT_ASSIGNED => return validate_seeded_assigned_agent(row),
        AGENT_CURRENT => false,
        AGENT_ENDED => true,
        other => return Err(format!("agent {id}: unknown state {other:?}")),
    };
    if !AGENT_START_MODES.contains(&row.start_mode.as_str()) {
        return Err(format!(
            "agent {id}: unknown start mode {:?}",
            row.start_mode
        ));
    }
    if ended != AGENT_END_REASONS.contains(&row.end_reason.as_str()) {
        return Err(format!(
            "agent {id}: end reason {:?} does not fit state {}",
            row.end_reason, row.state
        ));
    }
    if ended && !row.tmux_window.is_empty() {
        return Err(format!("agent {id}: an ended agent holds no window"));
    }
    if ended && (row.live_subagents != 0 || row.stop_pending) {
        return Err(format!(
            "agent {id}: an ended agent holds no subagents and no pending Stop"
        ));
    }
    Ok(())
}

/// `AssignedAgentHasNoSession`: an assigned agent has a name and nothing
/// else — no start mode, host, start, end or session fact.
fn validate_seeded_assigned_agent(row: &Agent) -> Result<(), String> {
    let launched = !row.start_mode.is_empty()
        || !row.host.is_empty()
        || !row.started_at.is_empty()
        || !row.ended_at.is_empty()
        || !row.end_reason.is_empty();
    if launched || agent_holds_session_facts(row) {
        return Err(format!(
            "agent {}: an assigned agent has never launched and holds no session",
            row.id
        ));
    }
    Ok(())
}

// -- The store seam -----------------------------------------------------------

/// The row operations the agent rules need, implemented by the module over its
/// tables ([`AgentTables`]) and by the board's in-memory twin over its rows.
/// No method decides anything.
pub trait AgentStore {
    /// Every agent `task_id` has had, current and ended.
    fn agents_of_task(&self, task_id: i64) -> Vec<Agent>;
    /// Whether an agent or an orchestrator row holds `name` (A4: a held name
    /// is taken; `OrchestratorNamesAreUnique`).
    fn name_held(&self, name: &str) -> bool;
    /// Insert with a generated id.
    fn insert_agent(&mut self, row: Agent);
    fn update_agent(&mut self, row: Agent);
    fn delete_agent(&mut self, id: i64);
    /// Delete every `SubagentEntry` of `task_id` (`EndedAgentHoldsNothing`:
    /// they all belong to its current agent, or to none).
    fn delete_subagent_entries_of(&mut self, task_id: i64);
    /// Point every entry of `task_id` not yet owned by an agent at `agent_id`.
    fn adopt_subagent_entries(&mut self, task_id: i64, agent_id: i64);
    /// Blank the six session facts on `task_id`'s Task row, bypassing the
    /// task write seam: the backfill's own write.
    fn blank_task_session_facts(&mut self, task_id: i64);
    /// The transaction's timestamp, in the store's spelling.
    fn now(&self) -> String;
    /// Where the name picker starts; the module seeds it from its clock.
    fn name_seed(&self) -> u64;
}

/// The task's one agent in `state`, or `None`. One per task for current
/// (`OneCurrentAgentPerTask`) and assigned (`OneOpenAgentPerTask`).
fn agent_in_state<S: AgentStore + ?Sized>(store: &S, task_id: i64, state: &str) -> Option<Agent> {
    store
        .agents_of_task(task_id)
        .into_iter()
        .find(|a| a.state == state)
}

/// `current_agent(task)`: the task's one current agent, or `None`.
pub fn current_agent<S: AgentStore + ?Sized>(store: &S, task_id: i64) -> Option<Agent> {
    agent_in_state(store, task_id, AGENT_CURRENT)
}

/// `assigned_agent(task)`: the task's one assigned agent, or `None`.
pub fn assigned_agent<S: AgentStore + ?Sized>(store: &S, task_id: i64) -> Option<Agent> {
    agent_in_state(store, task_id, AGENT_ASSIGNED)
}

/// `display_agent(task)` over the task's agents (A18): the one not ended
/// (assigned or current), else the one that ended last; on a tie, the first.
/// The module twin of the host's `models::display_agent`, with its tie rule.
pub fn display_agent(agents: &[Agent]) -> Option<&Agent> {
    let mut last_ended: Option<&Agent> = None;
    for agent in agents {
        if agent.state != AGENT_ENDED {
            return Some(agent);
        }
        if last_ended.is_none_or(|l| agent.ended_at > l.ended_at) {
            last_ended = Some(agent);
        }
    }
    last_ended
}

/// Pick a free name for `task_id`: the first one no Agent row holds (A4).
/// The task id is mixed into the store's seed: the clock does not move inside
/// one reducer, so a backfill naming many tasks would otherwise start every
/// pick at the same name and walk past the names just picked.
fn free_agent_name<S: AgentStore + ?Sized>(store: &S, task_id: i64) -> String {
    let seed = store.name_seed().wrapping_add(task_id as u64);
    pick_agent_name(seed, |n| store.name_held(n))
}

/// `AssignAgentOnTaskCreated` (A17): give a newly created task its assigned
/// agent. Called by the one task write seam on each side, on a true create
/// (generated id) only — a seed brings its own agents.
pub fn assign_agent_on_task_created<S: AgentStore + ?Sized>(store: &mut S, task_id: i64) {
    let name = free_agent_name(store, task_id);
    store.insert_agent(Agent {
        task_id,
        name,
        state: AGENT_ASSIGNED.into(),
        ..blank_agent()
    });
}

/// Start a new current agent for `task`, with a free name and the task's
/// window.
fn create_agent<S: AgentStore + ?Sized>(
    store: &mut S,
    task_id: i64,
    host: &str,
    start_mode: &str,
    shape: impl FnOnce(Agent) -> Agent,
) {
    let name = free_agent_name(store, task_id);
    let now = store.now();
    store.insert_agent(shape(new_agent(task_id, &name, host, start_mode, &now)));
}

/// End `task_id`'s current agent, if it has one, for `reason`.
pub fn end_current_agent<S: AgentStore + ?Sized>(store: &mut S, task_id: i64, reason: &str) {
    if let Some(agent) = current_agent(store, task_id) {
        let now = store.now();
        store.update_agent(ended_agent(agent, reason, &now));
        store.delete_subagent_entries_of(task_id);
    }
}

/// `StartAgentOnFreshLaunch`: launch the task's assigned agent if it has one
/// (A17); otherwise end its current agent as replaced and start a new one.
/// Called by the dispatch claim, after the claim's task write succeeded;
/// `task` is the claimed row.
pub fn start_agent_on_fresh_launch<S: AgentStore + ?Sized>(
    store: &mut S,
    task: &Task,
    requester: &str,
    start_mode: &str,
) {
    // The task's launch count carries over (`core.allium: Agent.window_launch`).
    let launches = store
        .agents_of_task(task.id)
        .iter()
        .map(|a| a.window_launch)
        .max()
        .unwrap_or_default();
    end_current_agent(store, task.id, AGENT_END_REPLACED);
    let waiting = assigned_agent(store, task.id);
    let name = match &waiting {
        Some(agent) => agent.name.clone(),
        None => free_agent_name(store, task.id),
    };
    // The claim stamps the agent's activity, so the dispatch watchdog
    // measures from the claim (`agent-health.allium`, `DispatchTask`).
    let claimed_at = store.now();
    let launched = Agent {
        last_pre_tool_use_at: claimed_at.clone(),
        window_launch: launches,
        ..new_agent(task.id, &name, requester, start_mode, &claimed_at)
    };
    match waiting {
        Some(agent) => store.update_agent(Agent {
            id: agent.id,
            ..launched
        }),
        None => store.insert_agent(launched),
    }
}

/// What every task write owes the task's current agent, decided by
/// [`agent_follow_up`]: `EndAgentWhenWorktreeGoes`. Called by the one task write seam on each side,
/// after the row is stored.
pub fn follow_task_write<S: AgentStore + ?Sized>(store: &mut S, prior: Option<&Task>, row: &Task) {
    match agent_follow_up(prior, row) {
        AgentFollowUp::Nothing => {}
        AgentFollowUp::End => end_current_agent(store, row.id, AGENT_END_WORKTREE_GONE),
    }
}

/// Change the task's current agent with `change`, if it has one: the one way a
/// session fact is written (`agents.allium`, step A4). Returns whether there
/// was an agent to change, so a caller can tell a hook that found none
/// (decision A15).
pub fn update_current_agent<S: AgentStore + ?Sized>(
    store: &mut S,
    task_id: i64,
    change: impl FnOnce(Agent) -> Agent,
) -> bool {
    match current_agent(store, task_id) {
        Some(agent) => {
            store.update_agent(change(agent));
            true
        }
        None => false,
    }
}

/// `AgentsGoWithTheirTask`: delete every agent `task_id` has had, which frees
/// their names (A4).
pub fn delete_agents_of<S: AgentStore + ?Sized>(store: &mut S, task_id: i64) {
    for agent in store.agents_of_task(task_id) {
        store.delete_agent(agent.id);
    }
}

/// `BackfillCurrentAgents`: give every task in `tasks` that has a worktree and
/// no current agent one, with a fresh name; move the session facts a Task row
/// still holds onto its current agent and blank them there; point its
/// subagent entries at that agent. A task with no worktree and no agent at
/// all gets an assigned one (A17). Idempotent: a second run finds the Task
/// facts blank, the entries owned and every task with an agent.
pub fn backfill_agents_into<S: AgentStore + ?Sized>(
    store: &mut S,
    tasks: impl IntoIterator<Item = Task>,
) {
    for task in tasks {
        let holds = task_holds_session_facts(&task);
        if current_agent(store, task.id).is_none() && !task.worktree.is_empty() {
            create_agent(
                store,
                task.id,
                &task.host,
                AGENT_BACKFILL_START_MODE,
                |agent| with_session_facts_of(agent, &task),
            );
        } else if holds {
            update_current_agent(store, task.id, |agent| with_session_facts_of(agent, &task));
        }
        match current_agent(store, task.id) {
            Some(agent) => store.adopt_subagent_entries(task.id, agent.id),
            // Facts and entries of a session nothing holds: dropped.
            None if holds => store.delete_subagent_entries_of(task.id),
            None => {}
        }
        if holds {
            store.blank_task_session_facts(task.id);
        }
        if task.worktree.is_empty() && store.agents_of_task(task.id).is_empty() {
            assign_agent_on_task_created(store, task.id);
        }
    }
}

// -- The module's store ---------------------------------------------------------

/// [`AgentStore`] over a reducer's live tables.
pub(crate) struct AgentTables<'a>(pub(crate) &'a ReducerContext);

impl AgentStore for AgentTables<'_> {
    fn agents_of_task(&self, task_id: i64) -> Vec<Agent> {
        self.0.db.agents().task_id().filter(&task_id).collect()
    }
    fn name_held(&self, name: &str) -> bool {
        name_taken(self.0, name)
    }
    fn insert_agent(&mut self, row: Agent) {
        self.0.db.agents().insert(Agent { id: 0, ..row });
    }
    fn update_agent(&mut self, row: Agent) {
        self.0.db.agents().id().update(row);
    }
    fn delete_agent(&mut self, id: i64) {
        self.0.db.agents().id().delete(id);
    }
    fn delete_subagent_entries_of(&mut self, task_id: i64) {
        delete_all_subagents(self.0, task_id);
    }
    fn adopt_subagent_entries(&mut self, task_id: i64, agent_id: i64) {
        for row in self
            .0
            .db
            .task_subagents()
            .task_id()
            .filter(&task_id)
            .filter(|e| e.agent_row == 0)
            .collect::<Vec<_>>()
        {
            // No primary key: delete and re-insert is the update.
            self.0.db.task_subagents().delete(row.clone());
            self.0.db.task_subagents().insert(TaskSubagent {
                agent_row: agent_id,
                ..row
            });
        }
    }
    fn blank_task_session_facts(&mut self, task_id: i64) {
        if let Some(task) = self.0.db.tasks().id().find(task_id) {
            self.0.db.tasks().id().update(without_session_facts(task));
        }
    }
    fn now(&self) -> String {
        now(self.0)
    }
    fn name_seed(&self) -> u64 {
        self.0.timestamp.to_micros_since_unix_epoch() as u64
    }
}

/// Run [`backfill_agents_into`] over every task in the store.
pub(crate) fn backfill_all_agents(ctx: &ReducerContext) {
    let tasks: Vec<Task> = ctx.db.tasks().iter().collect();
    backfill_agents_into(&mut AgentTables(ctx), tasks);
}

// -- Reducers -----------------------------------------------------------------

/// `BackfillCurrentAgents`, on request: `store import` calls it once its rows
/// are written. Idempotent, and it only ever adds an agent the invariant
/// `CurrentAgentTracksWorktree` already requires, so any caller may run it.
#[spacetimedb::reducer]
pub fn backfill_agents(ctx: &ReducerContext) -> Result<(), String> {
    backfill_all_agents(ctx);
    Ok(())
}
