# A module the source never writes -- `const_set` makes this one, a C
# extension makes `ERB::Escape` -- mixes in all the same. The directive used to
# read the constant and stop, so the methods never arrived and nothing said so.
module Host; end
Host.const_set(:Made, Module.new {
  def tag(s) = "<#{s}>"
  private :tag
})

class Includer
  include Host::Made
  def call = tag("included")
end
p Includer.new.call
p Includer.include?(Host::Made)

module Extender
  extend Host::Made
  def self.call = tag("extended")
end
p Extender.call

module Functions
  include Host::Made
  module_function :tag
end
p Functions.tag("module_function")
p Functions.singleton_methods

Alias = Host::Made
module Renamed
  include Alias
end
p Renamed.ancestors

begin
  class Missing
    include Host::Nowhere
  end
rescue NameError => e
  puts e.message
end

begin
  module Nothing
    module_function :nowhere
  end
rescue NameError => e
  puts e.message
end
__END__
"<included>"
true
"<extended>"
"<module_function>"
[:tag]
[Renamed, Host::Made]
uninitialized constant Host::Nowhere
undefined method 'nowhere' for module 'Nothing'
