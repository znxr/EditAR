(type_identifier) @type
[(integral_type) (floating_point_type) (boolean_type) (void_type)] @type
(class_declaration name: (identifier) @type)
(interface_declaration name: (identifier) @type)
(enum_declaration name: (identifier) @type)
(method_declaration name: (identifier) @function)
(function_definition name: (identifier) @function)
(method_invocation name: (identifier) @function)
(juxt_function_call name: (identifier) @function)
(map_item key: (identifier) @property)
(marker_annotation) @attribute
(annotation name: (_) @attribute)
[(true) (false) (null_literal)] @boolean
[(decimal_integer_literal) (decimal_floating_point_literal) (hex_integer_literal)] @number
(string_literal) @string
(string_interpolation (_) @none)
[(line_comment) (block_comment)] @comment
["+" "-" "*" "/" "%" "=" "==" "!=" "<" ">" "<=" ">=" "&&" "||" "!" "->" "+=" "-="] @operator
["." "," ";" ":"] @punctuation
