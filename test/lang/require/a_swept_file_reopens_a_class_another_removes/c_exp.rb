module RZ
  class One < Exception
    def a = 1
  end
  class Many < One
  end
  autoload :Agg, File.expand_path("a_agg", __dir__)
end
