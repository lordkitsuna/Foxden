//! `Directory`: the entries, and the server answering for them.

use std::sync::Arc;
use std::sync::Mutex;

use futures_util::SinkExt;
use futures_util::StreamExt;
use ldap3_proto::LdapCodec;
use ldap3_proto::simple::LdapFilter;
use ldap3_proto::simple::LdapMsg;
use ldap3_proto::simple::LdapPartialAttribute;
use ldap3_proto::simple::LdapResultCode;
use ldap3_proto::simple::LdapSearchResultEntry;
use ldap3_proto::simple::LdapSearchScope;
use ldap3_proto::simple::SearchRequest;
use ldap3_proto::simple::ServerOps;
use ldap3_proto::simple::SimpleBindRequest;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio_util::codec::Framed;

/// A directory entry.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Its distinguished name.
    pub dn: String,
    /// What a bind as this entry needs; empty for none possible.
    pub password: String,
    /// Attribute names and values.
    pub attributes: Vec<(String, Vec<String>)>,
}

impl Entry {
    /// An entry with `attributes` given as (name, value) pairs.
    #[must_use]
    pub fn new(dn: &str, password: &str, attributes: &[(&str, &str)]) -> Self {
        let mut grouped: Vec<(String, Vec<String>)> = Vec::new();
        for (name, value) in attributes {
            match grouped
                .iter_mut()
                .find(|(known, _)| known.eq_ignore_ascii_case(name))
            {
                Some((_, values)) => values.push((*value).to_owned()),
                None => grouped.push(((*name).to_owned(), vec![(*value).to_owned()])),
            }
        }
        Self {
            dn: dn.to_owned(),
            password: password.to_owned(),
            attributes: grouped,
        }
    }

    fn values(&self, name: &str) -> Option<&[String]> {
        self.attributes
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, values)| values.as_slice())
    }
}

/// The entries a test serves.
#[derive(Debug, Clone, Default)]
pub struct Directory {
    /// What it holds.
    pub entries: Vec<Entry>,
    /// Whether a search needs no bind first.
    pub anonymous_search: bool,
    /// The most entries a search answers (then `sizeLimitExceeded`, as
    /// servers answer); 0 for no limit.
    pub size_limit: usize,
}

/// A served directory: its URL and what it was asked.
#[derive(Debug, Clone)]
pub struct Served {
    /// `ldap://127.0.0.1:<port>`.
    pub url: String,
    /// The filters searched for, in order.
    pub searches: Arc<Mutex<Vec<LdapFilter>>>,
    /// The DNs bound as (successfully or not), in order.
    pub binds: Arc<Mutex<Vec<String>>>,
}

impl Directory {
    /// Serves the directory on a local port for as long as the runtime
    /// runs.
    ///
    /// # Panics
    /// No local port can be bound.
    pub async fn serve(self) -> Served {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a local port");
        let address = listener.local_addr().expect("its address");
        let served = Served {
            url: format!("ldap://{address}"),
            searches: Arc::default(),
            binds: Arc::default(),
        };
        let directory = Arc::new(self);
        let log = served.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(answer(Arc::clone(&directory), log.clone(), socket));
            }
        });
        served
    }
}

/// One client connection.
async fn answer(directory: Arc<Directory>, log: Served, socket: TcpStream) {
    let mut framed = Framed::new(socket, LdapCodec::default());
    let mut bound = false;
    while let Some(Ok(message)) = framed.next().await {
        let Ok(operation) = ServerOps::try_from(message) else {
            return;
        };
        let answers = match operation {
            ServerOps::SimpleBind(request) => {
                log.binds
                    .lock()
                    .expect("not poisoned")
                    .push(request.dn.clone());
                let (answer, success) = bind(&directory, &request);
                bound = success;
                vec![answer]
            }
            ServerOps::Search(request) => {
                log.searches
                    .lock()
                    .expect("not poisoned")
                    .push(request.filter.clone());
                search(&directory, &request, bound)
            }
            ServerOps::Unbind(_) => return,
            ServerOps::Abandon { .. } | ServerOps::Whoami(_) | ServerOps::Compare(_) => continue,
        };
        for answer in answers {
            if framed.send(answer).await.is_err() {
                return;
            }
        }
    }
}

/// A bind's answer and whether it authenticated anyone.
fn bind(directory: &Directory, request: &SimpleBindRequest) -> (LdapMsg, bool) {
    if request.pw.is_empty() {
        // Anonymous, or an unauthenticated bind (RFC 4513 5.1.2): success,
        // but nobody is authenticated.
        return (request.gen_success(), false);
    }
    let entry = directory
        .entries
        .iter()
        .find(|entry| entry.dn.eq_ignore_ascii_case(&request.dn));
    match entry {
        Some(entry) if !entry.password.is_empty() && entry.password == request.pw => {
            (request.gen_success(), true)
        }
        _ => (request.gen_invalid_cred(), false),
    }
}

/// A search's answers: the matching entries under the base, then done.
fn search(directory: &Directory, request: &SearchRequest, bound: bool) -> Vec<LdapMsg> {
    if !bound && !directory.anonymous_search {
        return vec![request.gen_error(
            LdapResultCode::InsufficentAccessRights,
            "bind first".to_owned(),
        )];
    }
    let base = request.base.to_ascii_lowercase();
    if request.scope == LdapSearchScope::Base {
        return read_base(directory, request, &base);
    }
    let mut answers = Vec::new();
    for entry in &directory.entries {
        let under_base = entry.dn.to_ascii_lowercase().ends_with(&base);
        if under_base && matches(entry, &request.filter) {
            if directory.size_limit > 0 && answers.len() == directory.size_limit {
                answers.push(request.gen_error(
                    LdapResultCode::SizeLimitExceeded,
                    "size limit exceeded".to_owned(),
                ));
                return answers;
            }
            answers.push(request.gen_result_entry(result_entry(entry, &request.attrs)));
        }
    }
    answers.push(request.gen_success());
    answers
}

/// A base-scope search: the entry named, which exists when stored or when
/// a stored entry is under it (the directory's parents are implied).
fn read_base(directory: &Directory, request: &SearchRequest, base: &str) -> Vec<LdapMsg> {
    let exists = directory.entries.iter().any(|entry| {
        let dn = entry.dn.to_ascii_lowercase();
        dn == base || dn.ends_with(&format!(",{base}"))
    });
    if !exists {
        return vec![request.gen_error(LdapResultCode::NoSuchObject, "no such entry".to_owned())];
    }
    let entry = LdapSearchResultEntry {
        dn: request.base.clone(),
        attributes: Vec::new(),
    };
    vec![request.gen_result_entry(entry), request.gen_success()]
}

fn matches(entry: &Entry, filter: &LdapFilter) -> bool {
    match filter {
        LdapFilter::And(filters) => filters.iter().all(|inner| matches(entry, inner)),
        LdapFilter::Or(filters) => filters.iter().any(|inner| matches(entry, inner)),
        LdapFilter::Not(inner) => !matches(entry, inner),
        LdapFilter::Equality(name, value) => entry
            .values(name)
            .is_some_and(|values| values.iter().any(|known| known.eq_ignore_ascii_case(value))),
        LdapFilter::Present(name) => {
            name.eq_ignore_ascii_case("objectClass") || entry.values(name).is_some()
        }
        _ => false,
    }
}

/// `entry` with the attributes asked for (all when none or `*`).
fn result_entry(entry: &Entry, wanted: &[String]) -> LdapSearchResultEntry {
    let all = wanted.is_empty() || wanted.iter().any(|name| name == "*");
    let mut attributes = Vec::new();
    for (name, values) in &entry.attributes {
        if all || wanted.iter().any(|asked| asked.eq_ignore_ascii_case(name)) {
            let mut bytes = Vec::new();
            for value in values {
                bytes.push(value.as_bytes().to_vec());
            }
            attributes.push(LdapPartialAttribute {
                atype: name.clone(),
                vals: bytes,
            });
        }
    }
    LdapSearchResultEntry {
        dn: entry.dn.clone(),
        attributes,
    }
}
