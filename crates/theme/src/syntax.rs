use gpui::Hsla;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SyntaxColors {
    pub keyword: Hsla,
    pub function: Hsla,
    pub type_name: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    pub comment: Hsla,
    pub operator: Hsla,
    pub punctuation: Hsla,
    pub identifier: Hsla,
    pub constant: Hsla,
}
