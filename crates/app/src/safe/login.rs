//! The safe and session clients share one login string. Only the form needs two fields.

pub fn split(login: &str) -> (&str, &str) {
    if let Some((domain, user)) = login.split_once('\\')
        && valid_pair(domain, user)
    {
        return (domain, user);
    }
    ("", login)
}

pub fn join(domain: &str, user: &str) -> Option<String> {
    let (domain, user) = (domain.trim(), user.trim());
    if domain.is_empty() {
        return Some(user.to_owned());
    }
    valid_pair(domain, user).then(|| format!(r"{domain}\{user}"))
}

fn valid_pair(domain: &str, user: &str) -> bool {
    !domain.is_empty()
        && !domain.contains(['\\', '/', '@'])
        && !domain.contains(char::is_whitespace)
        && !user.is_empty()
        && user == user.trim()
        && !user.contains(['\\', '@'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netbios_and_dns_domains_round_trip() {
        for domain in ["CORP", "corp.example.com"] {
            let login = join(&format!(" {domain} "), " alice ").unwrap();
            assert_eq!(login, format!(r"{domain}\alice"));
            assert_eq!(split(&login), (domain, "alice"));
        }
    }

    #[test]
    fn existing_logins_and_password_only_identities_survive_edits() {
        for login in [
            "",
            "alice",
            "alice@corp.example.com",
            r".\alice",
            r"CORP\alice",
            r"a\b\c",
        ] {
            let (domain, user) = split(login);
            assert_eq!(join(domain, user).as_deref(), Some(login));
            assert_eq!(join(" ", login).as_deref(), Some(login));
        }
    }

    #[test]
    fn a_domain_requires_an_unqualified_user() {
        for user in [" ", r"OTHER\alice", "alice@example.com"] {
            assert_eq!(join("CORP", user), None);
        }
        assert_eq!(join(r"CORP\", "alice"), None);
    }
}
