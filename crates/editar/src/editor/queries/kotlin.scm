(user_type (identifier) @type)
(class_declaration name: (identifier) @type)
(object_declaration name: (identifier) @type)
(type_alias type: (identifier) @type)
(type_parameter (identifier) @type)
(enum_entry (identifier) @constant)
(function_declaration name: (identifier) @function)
(call_expression . (identifier) @function)
(call_expression . (navigation_expression (identifier) @function .))
(value_argument . (identifier) @property "=")
(annotation) @attribute
(file_annotation) @attribute
((identifier) @boolean (#any-of? @boolean "true" "false" "null"))
(label) @label
[(number_literal) (float_literal)] @number
[(string_literal) (multiline_string_literal) (character_literal)] @string
(escape_sequence) @escape
(interpolation (_) @none)
[(line_comment) (block_comment) (shebang)] @comment
["+" "-" "*" "/" "%" "=" "==" "!=" "===" "!==" "<" ">" "<=" ">=" "&&" "||" "!" "!!" "?:" "?." "->" ".." "..<" "+=" "-=" "*=" "/=" "%=" "++" "--"] @operator
["." "," ";" ":" "::"] @punctuation
