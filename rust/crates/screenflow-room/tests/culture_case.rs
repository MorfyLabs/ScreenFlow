//! A ordem do `OrderBy` de textos do .NET em pt-BR (ICU, `CurrentCulture`): letras primeiro, acentos depois, e a
//! maiúscula só desempata, depois da minúscula. Conferido com o .NET 10 em pt-BR (a mesma lista dá a mesma ordem).

use screenflow_room::culture::compare;
use std::cmp::Ordering;

#[test]
fn case_only_breaks_ties_lowercase_first() {
    let mut list = vec!["Janela · b", "Janela · B", "Janela · a", "Janela · A", "Janela · é", "Janela · e", "Janela · f"];
    list.sort_by(|a, b| compare(a, b));
    assert_eq!(list, ["Janela · a", "Janela · A", "Janela · b", "Janela · B", "Janela · e", "Janela · é", "Janela · f"]);
    assert_eq!(compare("Chrome", "Chrome"), Ordering::Equal);
    assert_eq!(compare("chrome", "Chrome"), Ordering::Less);
}
