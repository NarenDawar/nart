pub const APP_NAME: &str = "Moss";

#[cfg(test)]
mod tests {
    #[test]
    fn name() {
        assert_eq!(super::APP_NAME, "Moss");
    }
}
