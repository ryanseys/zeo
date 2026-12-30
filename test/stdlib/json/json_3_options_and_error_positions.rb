# The `:exn` row builds `a << a`, the one cycle this program leaves behind.
#@ gccheck: cycle leak: 1 objects (Array x1)
# json 3: comments and duplicate keys are errors unless asked for, an unknown
# option is an ArgumentError, the additions are gone, and a ParserError says
# where it happened.
require 'json'
def t(label)
  r = yield
  puts "#{label} => #{r.inspect}"
rescue Exception => e
  puts "#{label} !! #{e.class}: #{e.message.inspect}"
end
["/* c */ [1]","[1] // x","[1, // y\n2]","[1] /","{\"a\":1,\"a\":2}","[\n{\"a\":1,\n \"b\":3, \"a\":2}]","\"\\udc00\"","\"\\ud800\"","[-Infinity]","[NaN]","[Infinity]","[N]","\"a\tb\"","\"\\q\"","[1,]","{\"a\":1,}","\"é\" x","[\"é\",x]","","  ","nul","[1 2]","{\"a\" 1}","{1:2}","[01]","{\"a\":1,b}","\"abc","[1","{\"a\":1","{\"é\":1,\"é\":2}","[1]\0","\"\\u12\"","1e400","-","[\"\xff\"]", "[-]","[1.]","{\"a\":1 \"b\"}","{\"a\"","{","[","\"\\ud800\\u0041\"", "[x]", "[\nx\n]", "@"*50,"{\"a\":[1,{\"b c\":x}]}"].each{|s|
 t(s.inspect){JSON.parse(s)}
 begin; JSON.parse(s); rescue JSON::ParserError=>e; p [e.line,e.column,e.json_path]; rescue Exception; end }
t(:cm){JSON.parse("/* a */ [1] // x",allow_comments: true)}
t(:cm2){JSON.parse("/* a [1]",allow_comments: true)}
t(:dup){JSON.parse('{"a":1,"a":2}',allow_duplicate_key: true)}
t(:unk){JSON.parse('[1]',foo: 1)}
t(:unk2){JSON.parse('[1]',foo: 1,bar: 2)}
t(:ca){JSON.parse('[1]',create_additions: true)}
t(:hash){JSON.parse('{"a":1}',{symbolize_names: true})}
t(:ctl){JSON.parse("\"a\tb\"",allow_control_characters: true)}
t(:esc){JSON.parse('"\q"',allow_invalid_escape: true)}
t(:mn){JSON.parse('[1]',max_nesting: -1)}
t(:mn2){JSON.parse('[1]',max_nesting: :a)}
t(:mn3){JSON.parse('[[1]]',max_nesting: 1.5)}
t(:nn){JSON.parse(nil)}
t(:oload){JSON.parse('{"a":[1,2]}',on_load: ->(x){x.is_a?(Integer)? x*2 : x})}
t(:oc){require 'ostruct';JSON.parse('{"a":[1,2]}',object_class: OpenStruct)}
t(:oc2){JSON.parse('{"a":[1,2]}',array_class: Set, freeze: true).then{[_1,_1["a"].frozen?]}}
t(:load){JSON.load('{"a":[1,2]}',proc{|x| p x; x})}
t(:loadnil){[JSON.load(nil),JSON.load("")]}
t(:loadsym){JSON.load('{"a":1}',symbolize_names: true)}
t(:gdup){JSON.generate({a: 1,"a"=>2})}
t(:gdup2){JSON.generate({a: 1,"a"=>2},allow_duplicate_key: true)}
t(:gdup3){JSON.generate({1=>1,"1"=>2})}
t(:ss){JSON.generate("</script> <!-- <script / \u2028",script_safe: true)}
t(:es){JSON.generate("/",escape_slash: true)}
t(:gu){JSON.generate(1,foo: 1)}
t(:bin){JSON.generate("\xff".b)}
t(:bin2){JSON.generate("\xff")}
t(:bin3){JSON.generate("é".b)}
t(:d){JSON.dump([1.0/0])}
t(:d2){JSON.dump([[1]],1)}
t(:d3){JSON.dump([1],nil,strict: true)}
t(:gnan){JSON.generate(0.0/0)}
t(:mg){JSON.methods(false).sort}
t(:mi){JSON.private_instance_methods(false).sort}
t(:st){JSON::State.new.to_h}
t(:sti){JSON::State.instance_methods(false).sort}
t(:frag){JSON::Fragment.new(1)}
t(:frag2){JSON.generate([JSON::Fragment.new("[ 1 ]")])}
t(:brk){JSON['[1]']}
t(:brk2){JSON[[1]]}
t(:km){JSON('[1]')}
t(:pg){JSON.pretty_generate({a: [1,{}],b: []})}
t(:gk){JSON.generate({nil=>1, 1.5=>2, :a=>3})}
t(:strict){JSON.generate({a: Object},strict: true)}
t(:obj){JSON.generate(1..2)}
t(:sk){JSON.generate({b: 1,a: 2},sort_keys: true)}
t(:rfc){JSON.generate({b: 1.0,a: 1e21,"é"=>"\u007f"},rfc8785: true)}
t(:coder){JSON::Coder.new{|o| o.to_s}.dump({a: Object})}
t(:exn){a=[];a<<a;JSON.generate(a)}
t(:ind){JSON.generate([1,[2]],indent: "--")}
t(:indmn){JSON.generate([1],max_nesting: -1)}
t(:errobj){begin;JSON.generate(0.0/0);rescue =>e;[e.invalid_object,e.detailed_message];end}
__END__
"/* c */ [1]" !! JSON::ParserError: "unexpected token '/*' at line 1 column 1"
[1, 1, "$"]
"[1] // x" !! JSON::ParserError: "unexpected token '//' at line 1 column 5"
[1, 5, "$"]
"[1, // y\n2]" !! JSON::ParserError: "unexpected token '//' at line 1 column 5"
[1, 5, "$[1]"]
"[1] /" !! JSON::ParserError: "unexpected token '/' at line 1 column 5"
[1, 5, "$"]
"{\"a\":1,\"a\":2}" !! JSON::ParserError: "duplicate key \"a\" at line 1 column 1"
[1, 1, "$.a"]
"[\n{\"a\":1,\n \"b\":3, \"a\":2}]" !! JSON::ParserError: "duplicate key \"a\" at line 2 column 1"
[2, 1, "$[0].a"]
"\"\\udc00\"" !! JSON::ParserError: "unpaired trailing surrogate at '\\udc00\"' at line 1 column 2"
[1, 2, "$"]
"\"\\ud800\"" !! JSON::ParserError: "incomplete surrogate pair at '\\ud800\"' at line 1 column 2"
[1, 2, "$"]
"[-Infinity]" !! JSON::ParserError: "invalid number: '-Infinity]' at line 1 column 2"
[1, 2, "$[0]"]
"[NaN]" !! JSON::ParserError: "unexpected token 'NaN]' at line 1 column 2"
[1, 2, "$[0]"]
"[Infinity]" !! JSON::ParserError: "unexpected token 'Infinity]' at line 1 column 2"
[1, 2, "$[0]"]
"[N]" !! JSON::ParserError: "unexpected token 'N]' at line 1 column 2"
[1, 2, "$[0]"]
"\"a\tb\"" !! JSON::ParserError: "invalid ASCII control character in string: \tb\" at line 1 column 3"
[1, 3, "$"]
"\"\\q\"" !! JSON::ParserError: "invalid escape character in string: '\\q\"' at line 1 column 2"
[1, 2, "$"]
"[1,]" !! JSON::ParserError: "unexpected character: ']' at line 1 column 4"
[1, 4, "$[1]"]
"{\"a\":1,}" !! JSON::ParserError: "expected object key, got: '}' at line 1 column 8"
[1, 8, "$"]
"\"é\" x" !! JSON::ParserError: "unexpected token at end of stream 'x' at line 1 column 5"
[1, 5, "$"]
"[\"é\",x]" !! JSON::ParserError: "unexpected character: 'x]' at line 1 column 6"
[1, 6, "$[1]"]
"" !! JSON::ParserError: "unexpected end of input at line 1 column 1"
[1, 1, "$"]
"  " !! JSON::ParserError: "unexpected end of input at line 1 column 3"
[1, 3, "$"]
"nul" !! JSON::ParserError: "unexpected token 'nul' at line 1 column 1"
[1, 1, "$"]
"[1 2]" !! JSON::ParserError: "expected ',' or ']' after array value at line 1 column 4"
[1, 4, "$[0]"]
"{\"a\" 1}" !! JSON::ParserError: "expected ':' after object key at line 1 column 6"
[1, 6, "$.a"]
"{1:2}" !! JSON::ParserError: "expected object key, got '1:2}' at line 1 column 2"
[1, 2, "$"]
"[01]" !! JSON::ParserError: "invalid number: '01]' at line 1 column 2"
[1, 2, "$[0]"]
"{\"a\":1,b}" !! JSON::ParserError: "expected object key, got: 'b}' at line 1 column 8"
[1, 8, "$"]
"\"abc" !! JSON::ParserError: "unexpected end of input, expected closing \" at line 1 column 5"
[1, 5, "$"]
"[1" !! JSON::ParserError: "expected ',' or ']' after array value at line 1 column 3"
[1, 3, "$[0]"]
"{\"a\":1" !! JSON::ParserError: "expected ',' or '}' after object value, got: EOF at line 1 column 7"
[1, 7, "$.a"]
"{\"é\":1,\"é\":2}" !! JSON::ParserError: "duplicate key \"é\" at line 1 column 1"
[1, 1, "$[\"é\"]"]
"[1]\u0000" !! JSON::ParserError: "unexpected token at end of stream  at line 1 column 4"
[1, 4, "$"]
"\"\\u12\"" !! JSON::ParserError: "incomplete unicode character escape sequence at '\\u12\"' at line 1 column 2"
[1, 2, "$"]
"1e400" => Infinity
"-" !! JSON::ParserError: "invalid number: '-' at line 1 column 1"
[1, 1, "$"]
"[\"\xFF\"]" => ["\xFF"]
"[-]" !! JSON::ParserError: "invalid number: '-]' at line 1 column 2"
[1, 2, "$[0]"]
"[1.]" !! JSON::ParserError: "invalid number: '1.]' at line 1 column 2"
[1, 2, "$[0]"]
"{\"a\":1 \"b\"}" !! JSON::ParserError: "expected ',' or '}' after object value, got: '\"b\"}' at line 1 column 8"
[1, 8, "$.a"]
"{\"a\"" !! JSON::ParserError: "expected ':' after object key at line 1 column 5"
[1, 5, "$.a"]
"{" !! JSON::ParserError: "expected object key, got EOF at line 1 column 2"
[1, 2, "$"]
"[" !! JSON::ParserError: "unexpected end of input at line 1 column 2"
[1, 2, "$[0]"]
"\"\\ud800\\u0041\"" !! JSON::ParserError: "invalid surrogate pair at '\\ud800\\u0041\"' at line 1 column 2"
[1, 2, "$"]
"[x]" !! JSON::ParserError: "unexpected character: 'x]' at line 1 column 2"
[1, 2, "$[0]"]
"[\nx\n]" !! JSON::ParserError: "unexpected character: 'x' at line 2 column 1"
[2, 1, "$[0]"]
"@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@" !! JSON::ParserError: "unexpected character: '@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@' at line 1 column 1"
[1, 1, "$"]
"{\"a\":[1,{\"b c\":x}]}" !! JSON::ParserError: "unexpected character: 'x}]}' at line 1 column 16"
[1, 16, "$.a[1][\"b c\"]"]
cm => [1]
cm2 !! JSON::ParserError: "unterminated comment, expected closing '*/' at line 1 column 1"
dup => {"a" => 2}
unk !! ArgumentError: "unknown keyword: foo"
unk2 !! ArgumentError: "unknown keywords: foo, bar"
ca !! ArgumentError: "unknown keyword: create_additions"
hash !! ArgumentError: "wrong number of arguments (given 2, expected 1)"
ctl => "a\tb"
esc => "q"
mn !! ArgumentError: "max_nesting must be >= 0 (got -1)"
mn2 !! TypeError: "no implicit conversion of Symbol into Integer"
mn3 !! JSON::NestingError: "nesting of 2 is too deep"
nn !! TypeError: "no implicit conversion of nil into String"
oload => {"a" => [2, 4]}
oc => #<OpenStruct a=[1, 2]>
oc2 => [{"a" => Set[1, 2]}, true]
"a"
1
2
[1, 2]
{"a" => [1, 2]}
load => {"a" => [1, 2]}
loadnil => [nil, nil]
loadsym => {a: 1}
gdup !! JSON::GeneratorError: "detected duplicate key \"a\" in {a: 1, \"a\" => 2}"
gdup2 => "{\"a\":1,\"a\":2}"
gdup3 !! JSON::GeneratorError: "detected duplicate key \"1\" in {1 => 1, \"1\" => 2}"
ss => "\"\\u003c/script> \\u003c!-- \\u003cscript / \u2028\""
es !! ArgumentError: "unknown keyword: escape_slash"
gu !! ArgumentError: "unknown keyword: foo"
bin !! JSON::GeneratorError: "\"\\xFF\" from ASCII-8BIT to UTF-8"
bin2 !! JSON::GeneratorError: "source sequence is illegal/malformed utf-8"
bin3 !! JSON::GeneratorError: "\"\\xC3\" from ASCII-8BIT to UTF-8"
d => "[Infinity]"
d2 !! JSON::NestingError: "nesting of 2 is too deep. Did you try to serialize objects with circular references?"
d3 => "[1]"
gnan !! JSON::GeneratorError: "NaN not allowed in JSON"
mg => [:[], :dump, :generate, :generator, :generator=, :load, :load_file, :load_file!, :parse, :parse!, :parser, :parser=, :pretty_generate, :state, :state=, :unsafe_load]
mi => [:dump, :generate, :load, :load_file, :load_file!, :parse, :parse!, :pretty_generate, :unsafe_load]
st => {indent: "", space: "", space_before: "", object_nl: "", array_nl: "", as_json: false, allow_nan: false, ascii_only: false, max_nesting: 100, script_safe: false, strict: false, depth: 0, buffer_initial_length: 1024, sort_keys: false, rfc8785: false, allow_duplicate_key: false}
sti => [:_generate_no_fallback, :allow_nan=, :allow_nan?, :array_nl, :array_nl=, :as_json, :as_json=, :ascii_only=, :ascii_only?, :buffer_initial_length, :buffer_initial_length=, :check_circular?, :configure, :depth, :depth=, :generate, :indent, :indent=, :max_nesting, :max_nesting=, :merge, :object_nl, :object_nl=, :rfc8785=, :rfc8785?, :script_safe, :script_safe=, :script_safe?, :sort_keys, :sort_keys=, :space, :space=, :space_before, :space_before=, :strict, :strict=, :strict?, :to_h, :to_hash]
frag !! TypeError: "no implicit conversion of Integer into String"
frag2 => "[[ 1 ]]"
brk => [1]
brk2 => "[1]"
km => [1]
pg => "{\n  \"a\": [\n    1,\n    {}\n  ],\n  \"b\": []\n}"
gk => "{\"\":1,\"1.5\":2,\"a\":3}"
strict !! JSON::GeneratorError: "#<Class:Object> not allowed in JSON"
obj => "\"1..2\""
sk => "{\"a\":2,\"b\":1}"
rfc => "{\"a\":1e+21,\"b\":1,\"é\":\"\u007F\"}"
coder => "{\"a\":\"Object\"}"
exn !! JSON::NestingError: "nesting of 101 is too deep. Did you try to serialize objects with circular references?"
ind => "[1,[2]]"
indmn !! ArgumentError: "max_nesting must be >= 0 (got -1)"
errobj => [NaN, "NaN not allowed in JSON (JSON::GeneratorError)\nInvalid object: NaN"]
