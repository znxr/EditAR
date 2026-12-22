["datasource" "generator" "model" "enum" "type"] @keyword
(comment) @comment
(developer_comment) @comment
(attribute) @attribute
(block_attribute_declaration) @attribute
(arguments) @none
(call_expression (identifier) @function)
(column_type) @type
(model_declaration (identifier) @type)
(enum_declaration (identifier) @type)
(type_declaration (identifier) @type)
(column_declaration . (identifier) @property)
(property_identifier) @property
(enumeral) @constant
(string) @string
(number) @number
[(true) (false) (null)] @boolean
"=" @operator
