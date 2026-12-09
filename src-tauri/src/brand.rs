pub const APP_NAME: &str = "Nart";

#[cfg(test)]
mod tests {
    #[test]
    fn name() {
        assert_eq!(super::APP_NAME, "Nart");
    }
}
