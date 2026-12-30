# Every method that takes a NAME accepts an object answering `to_str`, refuses
# one whose `to_str` lies, and lets an error raised inside `to_str` out.
class Name
  def initialize(text) = @text = text
  def to_str = @text
end

class Liar
  def to_str = 5
end

class Thrower
  def to_str = raise(NoMethodError, "from to_str")
end

def n(text) = Name.new(text)

def try(label)
  puts "#{label}: #{yield.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}"
end

class Target
  VALUE = 1
  OTHER = 2
  @@shared = 3
  def initialize = @ivar = 4
  def greet = :hello
  def secret = :secret
  private def hidden = :hidden
  protected def guarded = :guarded
end

obj = Target.new

try("send") { obj.send(n("greet")) }
try("__send__") { obj.__send__(n("greet")) }
try("public_send") { obj.public_send(n("greet")) }
try("respond_to?") { obj.respond_to?(n("greet")) }
try("method") { obj.method(n("greet")).call }
try("public_method") { obj.public_method(n("greet")).call }
try("define_singleton_method") { obj.define_singleton_method(n("mine")) { :mine } }
try("singleton_method") { obj.singleton_method(n("mine")).call }
try("to_enum") { [1, 2].to_enum(n("map")).with_index.to_a }
try("instance_variable_get") { obj.instance_variable_get(n("@ivar")) }
try("instance_variable_set") { obj.instance_variable_set(n("@other"), 5) }
try("instance_variable_defined?") { obj.instance_variable_defined?(n("@other")) }
try("remove_instance_variable") { obj.remove_instance_variable(n("@other")) }

try("instance_method") { Target.instance_method(n("greet")).name }
try("public_instance_method") { Target.public_instance_method(n("greet")).name }
try("method_defined?") { Target.method_defined?(n("greet")) }
try("public_method_defined?") { Target.public_method_defined?(n("greet")) }
try("private_method_defined?") { Target.private_method_defined?(n("hidden")) }
try("protected_method_defined?") { Target.protected_method_defined?(n("guarded")) }
try("define_method") { Target.define_method(n("made")) { :made } }
try("alias_method") { Target.alias_method(n("again"), n("greet")) }
try("undef_method") { Target.undef_method(n("again")); obj.respond_to?(:again) }
try("remove_method") { Target.remove_method(n("made")); obj.respond_to?(:made) }
try("private") { Target.send(:private, n("secret")); obj.respond_to?(:secret) }
try("public") { Target.send(:public, n("secret")); obj.respond_to?(:secret) }
try("attr_accessor") { Target.attr_accessor(n("size")) }
try("attr_reader") { Target.attr_reader(n("width")) }
try("attr_writer") { Target.attr_writer(n("height")) }
try("attr") { Target.attr(n("depth")) }

try("const_get") { Target.const_get(n("VALUE")) }
try("const_defined?") { Target.const_defined?(n("VALUE")) }
try("const_set") { Target.const_set(n("ADDED"), 6) }
try("const_source_location") { Target.const_source_location(n("VALUE")).last }
try("private_constant") { Target.private_constant(n("OTHER")); Target.constants.include?(:OTHER) }
try("public_constant") { Target.public_constant(n("OTHER")); Target.constants.include?(:OTHER) }
try("remove_const") { Target.send(:remove_const, n("ADDED")) }
try("class_variable_get") { Target.class_variable_get(n("@@shared")) }
try("class_variable_set") { Target.class_variable_set(n("@@more"), 7) }
try("class_variable_defined?") { Target.class_variable_defined?(n("@@more")) }
try("remove_class_variable") { Target.remove_class_variable(n("@@more")) }

scope = binding
try("local_variable_set") { scope.local_variable_set(n("fresh"), 8) }
try("local_variable_get") { scope.local_variable_get(n("fresh")) }
try("local_variable_defined?") { scope.local_variable_defined?(n("fresh")) }

[Liar.new, Thrower.new, 5, nil, "\xFF"].each do |bad|
  puts "-- #{bad.class}"
  try("send") { obj.send(bad) }
  try("method") { obj.method(bad) }
  try("define_method") { Target.define_method(bad) {} }
  try("alias_method") { Target.alias_method(:fine, bad) }
  try("attr_reader") { Target.attr_reader(bad) }
  try("const_get") { Target.const_get(bad) }
  try("instance_variable_get") { obj.instance_variable_get(bad) }
  try("class_variable_get") { Target.class_variable_get(bad) }
  try("instance_method") { Target.instance_method(bad) }
end
__END__
send: :hello
__send__: :hello
public_send: :hello
respond_to?: true
method: :hello
public_method: :hello
define_singleton_method: :mine
singleton_method: :mine
to_enum: [[1, 0], [2, 1]]
instance_variable_get: 4
instance_variable_set: 5
instance_variable_defined?: true
remove_instance_variable: 5
instance_method: :greet
public_instance_method: :greet
method_defined?: true
public_method_defined?: true
private_method_defined?: true
protected_method_defined?: true
define_method: :made
alias_method: :again
undef_method: false
remove_method: false
private: false
public: true
attr_accessor: [:size, :size=]
attr_reader: [:width]
attr_writer: [:height=]
attr: [:depth]
const_get: 1
const_defined?: true
const_set: 6
const_source_location: 25
private_constant: false
public_constant: true
remove_const: 6
class_variable_get: 3
class_variable_set: 7
class_variable_defined?: true
remove_class_variable: 7
local_variable_set: 8
local_variable_get: 8
local_variable_defined?: true
-- Liar
send: TypeError
method: TypeError
define_method: TypeError
alias_method: TypeError
attr_reader: TypeError
const_get: TypeError
instance_variable_get: TypeError
class_variable_get: TypeError
instance_method: TypeError
-- Thrower
send: NoMethodError
method: NoMethodError
define_method: NoMethodError
alias_method: NoMethodError
attr_reader: NoMethodError
const_get: NoMethodError
instance_variable_get: NoMethodError
class_variable_get: NoMethodError
instance_method: NoMethodError
-- Integer
send: TypeError
method: TypeError
define_method: TypeError
alias_method: TypeError
attr_reader: TypeError
const_get: TypeError
instance_variable_get: TypeError
class_variable_get: TypeError
instance_method: TypeError
-- NilClass
send: TypeError
method: TypeError
define_method: TypeError
alias_method: TypeError
attr_reader: TypeError
const_get: TypeError
instance_variable_get: TypeError
class_variable_get: TypeError
instance_method: TypeError
-- String
send: EncodingError
method: EncodingError
define_method: EncodingError
alias_method: EncodingError
attr_reader: EncodingError
const_get: EncodingError
instance_variable_get: EncodingError
class_variable_get: EncodingError
instance_method: EncodingError
