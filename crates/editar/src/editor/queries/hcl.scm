(block . (identifier) @keyword.block)
(attribute . (identifier) @property)
(object_elem key: (expression (variable_expr (identifier) @property)))
(get_attr (identifier) @property)
(function_call . (identifier) @function)
[(bool_lit) (null_lit)] @boolean
(numeric_lit) @number
[(string_lit) (quoted_template) (heredoc_template)] @string
(template_interpolation (_) @none)
(comment) @comment
["=" "==" "!=" "<" ">" "<=" ">=" "&&" "||" "!" "?" "=>" "+" "-" "*" "/" "%"] @operator
["." "," ":"] @punctuation
["for" "in" "if" "else" "endif" "endfor"] @keyword
