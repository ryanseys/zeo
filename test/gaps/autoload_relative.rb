# ruby 4.1 adds `autoload_relative` to `Module` and `Kernel`: an `autoload`
# whose path is taken from the file that wrote it.
p Kernel.singleton_methods(false).grep(/autoload/).sort
p Kernel.private_instance_methods(false).grep(/autoload/).sort
p Module.instance_methods(false).grep(/autoload/).sort

module Lib
  autoload_relative :Part, "lib/part"
end
p Lib.autoload?(:Part).delete_prefix(__dir__)

autoload_relative :Sprocket, "./sprocket.rb"
p autoload?(:Sprocket).delete_prefix(__dir__)
__END__
[:autoload, :autoload?, :autoload_relative]
[:autoload, :autoload?, :autoload_relative]
[:autoload, :autoload?, :autoload_relative]
"/lib/part"
"/sprocket.rb"
