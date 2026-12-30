puts "loud.rb ran"
module Lib
  module Loud
    MARK = "!"
    def say = super + MARK
  end
end
