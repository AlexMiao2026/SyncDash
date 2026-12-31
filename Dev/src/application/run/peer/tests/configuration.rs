mod link_tests {
    use crate::run::peer::configuration::absolute_peer_root;

    #[test]
    fn a_posix_peer_root_gets_its_leading_slash_back() {
        assert_eq!(absolute_peer_root("Users/ben/Code"), "/Users/ben/Code");
        assert_eq!(absolute_peer_root("srv/data"), "/srv/data");
    }

    #[test]
    fn a_windows_peer_root_is_already_absolute() {
        assert_eq!(absolute_peer_root("C:/Users/ben"), "C:/Users/ben");
        assert_eq!(absolute_peer_root(r"D:\Code"), r"D:\Code");
    }
}
