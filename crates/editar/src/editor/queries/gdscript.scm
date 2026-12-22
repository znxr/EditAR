(type (identifier) @type)
(class_definition name: (name) @type)
(class_name_statement name: (name) @type)
(enum_definition name: (name) @type)
(function_definition name: (name) @function)
(call . (identifier) @function)
(attribute_call . (identifier) @function)
(signal_statement name: (name) @function)
(attribute (identifier) @property .)
(annotation) @attribute
(const_statement name: (name) @constant)
[(true) (false) (null)] @boolean
[(integer) (float)] @number
[(string) (string_name) (node_path) (get_node)] @string
(escape_sequence) @escape
[(comment) (region_start) (region_end)] @comment
["+" "-" "*" "/" "%" "=" "==" "!=" "<" ">" "<=" ">=" "&&" "||" "!" "->" ":=" "+=" "-=" "*=" "/="] @operator
["." "," ";" ":"] @punctuation
["class" "class_name" "const" "enum" "extends" "func" "signal" "var" "if" "elif" "else" "for" "in" "is" "as" "and" "or" "not" "match" "when" "while" "return" "await"] @keyword
[(static_keyword) (pass_statement) (break_statement) (continue_statement)] @keyword
