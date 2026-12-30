module App
  module Backend
    class Simple
      module Implementation
        include Base
      end
      include Implementation
    end
  end
end
