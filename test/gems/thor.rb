# A command and its argument.
require "thor"
class CLI < Thor
  desc "hi NAME", "greets"
  def hi(name) = puts("hi #{name}")
end
CLI.start(%w[hi bob])
__END__
hi bob
