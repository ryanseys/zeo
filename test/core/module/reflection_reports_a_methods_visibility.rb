# The `*_method_defined?` family, `public_instance_method` and `public_method`
# each report visibility, and a failed lookup names what was asked of what.

def report(label)
  puts "#{label}: #{yield.inspect}"
rescue NameError => e
  puts "#{label}: #{e.class}: #{e.message} (#{e.name.inspect}, #{e.receiver.inspect})"
end

class Base
  def open = 1
  private def closed = 1
  protected def shared = 1
end

class Derived < Base
end

[Base, Derived].each do |c|
  [true, false].each do |inherit|
    report("#{c} inherit=#{inherit}") do
      [
        c.method_defined?(:open, inherit),
        c.public_method_defined?(:open, inherit),
        c.private_method_defined?(:closed, inherit),
        c.protected_method_defined?(:shared, inherit),
        c.public_method_defined?(:closed, inherit),
      ]
    end
  end
end
report("a core method") { [String.method_defined?(:upcase, false), String.method_defined?(:object_id, false)] }

report("public_instance_method, private") { Base.public_instance_method(:closed) }
report("public_instance_method, protected") { Base.public_instance_method(:shared) }
report("public_instance_method, missing") { Base.public_instance_method(:nope) }
report("public_method, private") { Base.new.public_method(:closed) }
report("public_method, protected") { Base.new.public_method(:shared) }
report("public_method, missing") { Base.new.public_method(:nope) }
report("instance_method, missing") { Base.instance_method(:nope) }
report("a module") { Comparable.instance_method(:nope) }
report("method, missing") { Base.new.method(:nope) }

# A definition made while a body runs takes that body's running visibility.
Dynamic = Class.new do
  private
  attr_accessor :a
  attr :b
  protected
  attr_reader :c
  public
  attr_writer :d
end
report("private accessors") { Dynamic.private_instance_methods(false).sort }
report("protected accessors") { Dynamic.protected_instance_methods(false) }
report("public accessors") { Dynamic.public_instance_methods(false) }
begin
  Dynamic.new.a
rescue NoMethodError => e
  puts e.message
end

# These names are private however they are defined.
class Special
  def body = 1
  define_method(:initialize_copy, instance_method(:body))
  define_method(:respond_to_missing?) { |*| false }
end
report("always private") { Special.private_instance_methods(false).sort }
report("still public") { Special.public_instance_methods(false) }
__END__
Base inherit=true: [true, true, true, true, false]
Base inherit=false: [true, true, true, true, false]
Derived inherit=true: [true, true, true, true, false]
Derived inherit=false: [false, false, false, false, false]
a core method: [true, false]
public_instance_method, private: NameError: method 'closed' for class 'Base' is private (:closed, Base)
public_instance_method, protected: NameError: method 'shared' for class 'Base' is protected (:shared, Base)
public_instance_method, missing: NameError: undefined method 'nope' for class 'Base' (:nope, Base)
public_method, private: NameError: method 'closed' for class 'Base' is private (:closed, Base)
public_method, protected: NameError: method 'shared' for class 'Base' is protected (:shared, Base)
public_method, missing: NameError: undefined method 'nope' for class 'Base' (:nope, Base)
instance_method, missing: NameError: undefined method 'nope' for class 'Base' (:nope, Base)
a module: NameError: undefined method 'nope' for module 'Comparable' (:nope, Comparable)
method, missing: NameError: undefined method 'nope' for class 'Base' (:nope, Base)
private accessors: [:a, :a=, :b]
protected accessors: [:c]
public accessors: [:d=]
private method 'a' called for an instance of Dynamic
always private: [:initialize_copy, :respond_to_missing?]
still public: [:body]
