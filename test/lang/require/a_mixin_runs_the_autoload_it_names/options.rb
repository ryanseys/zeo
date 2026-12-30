puts "options.rb ran"
module Lib
  module Options
    def self.included(base) = base.extend(ClassMethods)

    module ClassMethods
      def define_options(*names) = (@options = names)
    end
  end
end
