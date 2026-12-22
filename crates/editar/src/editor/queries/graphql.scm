(named_type (name) @type)
(object_type_definition (name) @type)
(interface_type_definition (name) @type)
(input_object_type_definition (name) @type)
(enum_type_definition (name) @type)
(union_type_definition (name) @type)
(scalar_type_definition (name) @type)
(field_definition (name) @property)
(input_value_definition (name) @property)
(argument (name) @property)
(object_field (name) @property)
(field (name) @function)
(operation_definition (name) @function)
(fragment_name) @type
(enum_value) @constant
(directive "@" @attribute (name) @attribute)
(variable) @constant
[(boolean_value) (null_value)] @boolean
[(int_value) (float_value)] @number
[(string_value) (description)] @string
(comment) @comment
["=" "!" "|" "&" "..."] @operator
":" @punctuation
