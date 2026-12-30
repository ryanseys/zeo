# `undef` on a class's singleton holds only until the name is defined again,
# whichever way that is spelled.
class Settings
  class << self
    def set(name, &body)
      singleton_class.class_eval do
        undef_method(name) if method_defined?(name)
        define_method(name, &body)
      end
    end
  end
  set(:root) { 1 }
  set(:root) { 2 }
end
class Child < Settings; end
p Settings.root, Child.root, Settings.respond_to?(:root)

single = Settings.singleton_class
retire = -> do
  single.undef_method(:root)
  begin
    Child.root
  rescue NoMethodError => e
    puts e.message
  end
end

retire.()
single.class_eval("def root = 3")
p Settings.root, Child.root, single.method_defined?(:root)
retire.()
def Settings.root = 4
p Settings.root, Child.root
retire.()
single.alias_method(:root, :name)
p Settings.root
retire.()
Settings.define_singleton_method(:root) { 5 }
p Settings.root, Settings.singleton_methods(false).sort
retire.()
p Settings.respond_to?(:root), single.method_defined?(:root)
__END__
2
2
true
undefined method 'root' for class Child
3
3
true
undefined method 'root' for class Child
4
4
undefined method 'root' for class Child
"Settings"
undefined method 'root' for class Child
5
[:root, :set]
undefined method 'root' for class Child
false
false
