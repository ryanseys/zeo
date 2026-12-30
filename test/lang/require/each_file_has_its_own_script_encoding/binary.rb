# -*- encoding: binary -*-
module BinaryFile
  def self.report
    p __ENCODING__
    p ["\xE3\x81\x82", "plain", ""].map { |s| [s, s.encoding] }
    p ["\u3042", "\u3042\u3044 #{1}", "x#{1}"].map { |s| [s, s.encoding] }
    p "\xFF".equal?("\xFF"), "\xFF".frozen?
    p "\xFF".freeze.equal?("\xFF".freeze), "plain".freeze.encoding
  end
end
